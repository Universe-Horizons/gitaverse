/**
 * `GitLocator`: finds a usable git executable and probes per-repository capabilities
 * (architecture.md §11, ADR-0002).
 */
import { posix, win32 } from 'node:path';

import type { RepositoryInfo } from '@git-averse/domain';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
} from '@git-averse/kernel';
import type {
  EnvPort,
  FileSystemPort,
  Platform,
  ProcessSpawnerPort,
  ProcessSpec,
} from '@git-averse/ports';

import { GitCommandBuilder } from '../command/builder.js';
import { filterInheritedEnv, pinnedEnvFor, type EnvPolicy } from '../command/env.js';
import { concatBytes } from '../exec/text-queue.js';

import {
  capabilitiesFor,
  compareGitVersions,
  minimumGitVersion,
  parseGitVersion,
  type GitInstallation,
  type RepoCapabilities,
} from './installation.js';

/** Dependencies of {@link GitLocator}. */
export interface GitLocatorDeps {
  readonly env: EnvPort;
  readonly fs: FileSystemPort;
  readonly spawner: ProcessSpawnerPort;
  readonly logger: Logger;
  /**
   * How the inherited environment is filtered for git children (ADR-0002 amendment
   * 2026-10-21). Default: the allowlist without `GIT_TRACE*`.
   */
  readonly envPolicy?: EnvPolicy;
}

/** Default deadline of one probe process (`git --version`, `rev-parse`). */
export const probeTimeoutMs = 15_000;

/** Commit-graph files above this size are not read to look for Bloom chunks. */
export const maxCommitGraphProbeBytes = 64 * 1024 * 1024;

interface Candidate {
  readonly path: string;
  readonly source: 'preferred' | 'PATH' | 'well-known';
}

interface ProbeOutput {
  readonly code: number | null;
  readonly stdout: string;
  readonly stderr: string;
}

function pathApi(platform: Platform): typeof posix {
  return platform === 'win32' ? win32 : posix;
}

/** Well-known install locations, searched after `PATH`, in order. */
export function wellKnownGitPaths(env: EnvPort): readonly string[] {
  switch (env.platform) {
    case 'win32': {
      const roots = [
        env.get('ProgramFiles'),
        env.get('ProgramW6432'),
        env.get('ProgramFiles(x86)'),
        (() => {
          const local = env.get('LOCALAPPDATA');
          return local === undefined ? undefined : win32.join(local, 'Programs');
        })(),
      ];
      const out: string[] = [];
      for (const root of roots) {
        if (root === undefined || root === '') continue;
        out.push(
          win32.join(root, 'Git', 'cmd', 'git.exe'),
          win32.join(root, 'Git', 'bin', 'git.exe'),
        );
      }
      out.push('C:\\Program Files\\Git\\cmd\\git.exe');
      return out;
    }
    case 'darwin':
      // Homebrew (Apple silicon, then Intel), MacPorts, the Command Line Tools; /usr/bin/git is
      // the xcode-select shim, which opens an install dialog when the tools are missing.
      return [
        '/opt/homebrew/bin/git',
        '/usr/local/bin/git',
        '/opt/local/bin/git',
        '/Library/Developer/CommandLineTools/usr/bin/git',
        '/usr/bin/git',
      ];
    case 'linux':
      return ['/usr/bin/git', '/usr/local/bin/git', '/bin/git', '/snap/bin/git'];
  }
}

function gitNotFound(searched: readonly string[]): AppError {
  return AppError.create({
    code: 'GitNotFound',
    message: {
      key: 'error.git.notInstalled',
      fallback: 'Git was not found. Install git {minimum} or newer, or choose its location.',
      params: { minimum: minimumGitVersion.raw },
    },
    details: { searched: [...searched] },
  });
}

function unsupported(path: string, version: string): AppError {
  return AppError.create({
    code: 'GitVersionUnsupported',
    message: {
      key: 'error.git.versionUnsupported',
      fallback: 'Git {version} at {path} is too old; version {minimum} or newer is required.',
      params: { version, path, minimum: minimumGitVersion.raw },
    },
    details: { path, gitVersion: version },
  });
}

/**
 * Locates git and probes repositories.
 *
 * Search order of `locate()`: the `preferred` path alone when given (an explicit choice never
 * silently falls back), otherwise every absolute directory of `PATH` (relative entries are
 * skipped so a repository cannot plant a `git`), then {@link wellKnownGitPaths}. Each candidate
 * must be a file whose `git --version` parses and is at least 2.39.
 */
export class GitLocator {
  readonly #d: GitLocatorDeps;

  constructor(deps: GitLocatorDeps) {
    this.#d = deps;
  }

  /**
   * @returns Ok with the first suitable installation; Err with `GitNotFound` (nothing found,
   * details.searched lists the candidates), `GitVersionUnsupported` (only too old gits were
   * found), `Cancelled` or `Timeout`.
   */
  async locate(preferred?: string, o?: CallOptions): AsyncResult<GitInstallation> {
    const candidates = this.#candidates(preferred);
    let tooOld: AppError | undefined;
    for (const c of candidates) {
      if (o?.signal?.aborted === true) return err(AppError.cancelled());
      const stat = await this.#d.fs.stat(c.path, o);
      if (!stat.ok) {
        if (stat.error.code === 'Cancelled' || stat.error.code === 'Timeout') return stat;
        continue;
      }
      if (stat.value?.kind !== 'file') continue;
      const inst = await this.#inspect(c.path, o);
      if (inst.ok) {
        this.#d.logger.debug('git.located', {
          executable: c.path,
          version: inst.value.version.raw,
          source: c.source,
        });
        return inst;
      }
      const code = inst.error.code;
      if (code === 'Cancelled' || code === 'Timeout') return inst;
      if (code === 'GitVersionUnsupported') tooOld ??= inst.error;
      this.#d.logger.debug('git.candidateRejected', { executable: c.path, code });
    }
    return err(tooOld ?? gitNotFound(candidates.map((c) => c.path)));
  }

  /**
   * Probes per-repository capabilities: object format (`rev-parse --show-object-format`),
   * reference storage, shallowness, and whether a commit-graph (file or chain) exists and
   * carries changed-path Bloom filters.
   *
   * @returns Err with `NotARepository`, `GitNotFound`, `Cancelled`, `Timeout` or `GitFailed`.
   */
  async probeRepo(
    inst: GitInstallation,
    repo: RepositoryInfo,
    o?: CallOptions,
  ): AsyncResult<RepoCapabilities> {
    const cmd = GitCommandBuilder.for(repo, inst)
      .sub('rev-parse')
      .flag('--show-object-format')
      .readOnly()
      .build();
    const spec: ProcessSpec = {
      executable: cmd.executable,
      args: cmd.args,
      ...(cmd.cwd === undefined ? {} : { cwd: cmd.cwd }),
      env: cmd.env,
      stdin: 'ignore',
      windowsHide: true,
    };
    const out = await this.#exec(spec, o);
    if (!out.ok) return out;
    if (out.value.code !== 0) {
      const notRepo = out.value.stderr.includes('not a git repository');
      return err(
        AppError.create({
          code: notRepo ? 'NotARepository' : 'GitFailed',
          message: {
            key: notRepo ? 'error.git.notARepository' : 'error.git.probeFailed',
            fallback: notRepo
              ? 'This folder is not a git repository.'
              : 'Could not probe the repository (exit code {exitCode}).',
            params: { exitCode: out.value.code ?? -1 },
          },
          details: {
            ...(out.value.code === null ? {} : { exitCode: out.value.code }),
            stderrTail: out.value.stderr,
            command: cmd.redactedArgv,
            path: repo.gitDir,
          },
        }),
      );
    }
    const objectFormat = out.value.stdout.trim() === 'sha256' ? 'sha256' : 'sha1';
    const p = pathApi(inst.platform);
    const common: string = repo.commonDir;
    const exists = (rel: string): Promise<boolean> => this.#d.fs.exists(p.join(common, rel), o);
    const [reftable, shallow] = await Promise.all([
      exists(p.join('reftable', 'tables.list')),
      exists('shallow'),
    ]);
    const graph = await this.#commitGraph(p, common, o);
    return ok(
      Object.freeze({
        objectFormat,
        hasCommitGraph: graph.present,
        changedPathsBloom: graph.bloom,
        refFormat: reftable ? 'reftable' : 'files',
        isShallow: shallow,
      }),
    );
  }

  #candidates(preferred: string | undefined): readonly Candidate[] {
    const { env } = this.#d;
    if (preferred !== undefined) return [{ path: preferred, source: 'preferred' }];
    const p = pathApi(env.platform);
    const names = env.platform === 'win32' ? ['git.exe'] : ['git'];
    const out: Candidate[] = [];
    const seen = new Set<string>();
    const add = (path: string, source: Candidate['source']): void => {
      const key = env.platform === 'win32' ? path.toLowerCase() : path;
      if (seen.has(key)) return;
      seen.add(key);
      out.push({ path, source });
    };
    const shim = '/usr/bin/git';
    for (const raw of (env.get('PATH') ?? '').split(env.pathSeparator)) {
      const dir = env.platform === 'win32' ? raw.replace(/^"(.*)"$/, '$1') : raw;
      if (dir === '' || !p.isAbsolute(dir)) continue;
      for (const name of names) {
        const path = p.join(dir, name);
        // On macOS the xcode-select shim is only a last resort (see wellKnownGitPaths).
        if (env.platform === 'darwin' && path === shim) continue;
        add(path, 'PATH');
      }
    }
    for (const path of wellKnownGitPaths(env)) add(path, 'well-known');
    return out;
  }

  async #inspect(path: string, o?: CallOptions): AsyncResult<GitInstallation> {
    const { env } = this.#d;
    const policy: EnvPolicy =
      this.#d.envPolicy?.inheritTrace === true ? { inheritTrace: true } : {};
    const base = filterInheritedEnv(env.inherited, env.platform, policy);
    const out = await this.#exec(
      {
        executable: path,
        args: ['--version'],
        env: { ...base, ...pinnedEnvFor(false, policy) },
        stdin: 'ignore',
        windowsHide: true,
      },
      o,
    );
    if (!out.ok) return out;
    if (out.value.code !== 0) {
      return err(
        AppError.create({
          code: 'GitNotFound',
          message: {
            key: 'error.git.notRunnable',
            fallback: '{path} is not a working git executable.',
            params: { path },
          },
          details: {
            path,
            ...(out.value.code === null ? {} : { exitCode: out.value.code }),
            stderrTail: out.value.stderr,
          },
        }),
      );
    }
    const version = parseGitVersion(out.value.stdout);
    if (!version.ok) return version;
    if (compareGitVersions(version.value, minimumGitVersion) < 0) {
      return err(unsupported(path, version.value.raw));
    }
    return ok(
      Object.freeze({
        executable: path,
        version: version.value,
        capabilities: capabilitiesFor(version.value, path, env.platform),
        env: base,
        platform: env.platform,
        ...(policy.inheritTrace === true ? { envPolicy: Object.freeze(policy) } : {}),
      }),
    );
  }

  /** Runs a short probe process, collecting its output. */
  async #exec(spec: ProcessSpec, o?: CallOptions): AsyncResult<ProbeOutput> {
    const child = this.#d.spawner.spawn(spec, {
      ...(o?.signal === undefined ? {} : { signal: o.signal }),
      timeoutMs: o?.timeoutMs ?? probeTimeoutMs,
    });
    if (!child.ok) {
      if (child.error.code === 'NotFound') {
        return err(gitNotFound([spec.executable]));
      }
      return child;
    }
    const h = child.value;
    const read = async (s: AsyncIterable<Uint8Array>): Promise<string> => {
      const chunks: Uint8Array[] = [];
      for await (const c of s) chunks.push(c);
      return new TextDecoder('utf-8', { fatal: false }).decode(concatBytes(chunks));
    };
    const [stdout, stderr, exit] = await Promise.all([read(h.stdout), read(h.stderr), h.exit]);
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    if (exit.code === null && exit.signal !== null) {
      // The spawner kills the probe on its deadline; nothing else signals it.
      return err(AppError.timeout(o?.timeoutMs ?? probeTimeoutMs));
    }
    return ok({ code: exit.code, stdout, stderr });
  }

  async #commitGraph(
    p: typeof posix,
    common: string,
    o?: CallOptions,
  ): Promise<{ readonly present: boolean; readonly bloom: boolean }> {
    const info = p.join(common, 'objects', 'info');
    const single = p.join(info, 'commit-graph');
    const chain = p.join(info, 'commit-graphs', 'commit-graph-chain');
    let tip: string | undefined;
    if (await this.#d.fs.exists(chain, o)) {
      const text = await this.#d.fs.readText(chain, o);
      const hashes = text.ok
        ? text.value.split(/\r?\n/).filter((l) => /^[0-9a-f]{40,64}$/.test(l))
        : [];
      const last = hashes[hashes.length - 1];
      if (last !== undefined) tip = p.join(info, 'commit-graphs', `graph-${last}.graph`);
    }
    if (tip === undefined && (await this.#d.fs.exists(single, o))) tip = single;
    if (tip === undefined) return { present: false, bloom: false };
    const stat = await this.#d.fs.stat(tip, o);
    if (!stat.ok || stat.value === null) return { present: false, bloom: false };
    if (stat.value.size > maxCommitGraphProbeBytes) {
      this.#d.logger.debug('git.commitGraph.tooLargeToProbe', { path: tip, size: stat.value.size });
      return { present: true, bloom: false };
    }
    const bytes = await this.#d.fs.readFile(tip, o);
    if (!bytes.ok) return { present: true, bloom: false };
    const chunks = commitGraphChunkIds(bytes.value);
    return {
      present: chunks.ok,
      bloom: chunks.ok && chunks.value.includes('BIDX') && chunks.value.includes('BDAT'),
    };
  }
}

/**
 * Chunk ids of a commit-graph file (`CGPH` header, version 1; see git's
 * `Documentation/gitformat-commit-graph.txt`).
 *
 * @returns Err with `ParseError` when the header or chunk table is malformed.
 */
export function commitGraphChunkIds(bytes: Uint8Array): Result<readonly string[]> {
  const bad = (why: string): Result<readonly string[]> =>
    err(
      AppError.create({
        code: 'ParseError',
        message: {
          key: 'error.git.commitGraph',
          fallback: 'Malformed commit-graph file: {why}.',
          params: { why },
        },
      }),
    );
  if (bytes.length < 8) return bad('short header');
  const magic = String.fromCharCode(bytes[0] ?? 0, bytes[1] ?? 0, bytes[2] ?? 0, bytes[3] ?? 0);
  if (magic !== 'CGPH') return bad('bad signature');
  if (bytes[4] !== 1) return bad('unsupported version');
  const count = bytes[6] ?? 0;
  const tableEnd = 8 + (count + 1) * 12;
  if (bytes.length < tableEnd) return bad('truncated chunk table');
  const ids: string[] = [];
  for (let i = 0; i < count; i++) {
    const at = 8 + i * 12;
    ids.push(
      String.fromCharCode(
        bytes[at] ?? 0,
        bytes[at + 1] ?? 0,
        bytes[at + 2] ?? 0,
        bytes[at + 3] ?? 0,
      ),
    );
  }
  return ok(ids);
}
