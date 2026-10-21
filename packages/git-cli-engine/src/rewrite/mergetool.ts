/**
 * `MergeToolCli`: launches an external merge tool on one conflicted file (F-097), the way
 * `git mergetool` does but without a shell: the base, ours and theirs stages are written to
 * temporary files next to the git directory, the tool runs with an argument template, and the
 * temporary files are removed when it exits. (`git mergetool` itself is not on the subcommand
 * allowlist: it runs configured shell strings.)
 */
import type { RepoRelativePath, RepositoryInfo } from '@git-averse/domain';
import {
  abortReason,
  err,
  ok,
  onAbort,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import { checkPaths } from './conflicts.js';
import { aborted, engineError, invalidArgument, type RewriteContext } from './internal/context.js';
import type {
  ConflictEntry,
  MergeToolCommand,
  MergeToolPort,
  MergeToolResult,
  StageInfo,
} from './types.js';

/** Largest stage the tool is given (bigger files are refused, not truncated). */
export const mergeToolMaxBytes = 256 * 1024 * 1024;

/** Placeholders of a {@link MergeToolCommand} argument template. */
export interface MergeToolFiles {
  readonly BASE: string;
  readonly LOCAL: string;
  readonly REMOTE: string;
  readonly MERGED: string;
}

const placeholder =
  /\$(?:\{(BASE|LOCAL|REMOTE|MERGED)\}|(BASE|LOCAL|REMOTE|MERGED)(?![A-Za-z0-9_]))/g;

/** Replaces `$BASE`/`${BASE}` (and LOCAL, REMOTE, MERGED) in every argument. */
export function expandToolArgs(args: readonly string[], files: MergeToolFiles): string[] {
  return args.map((a) =>
    a.replace(placeholder, (_m, braced: string | undefined, bare: string | undefined) => {
      // The pattern captures only the four placeholder names.
      const name = (braced ?? bare) as keyof MergeToolFiles;
      return files[name];
    }),
  );
}

/** `name.ext` → `name_<TAG>_<n>.ext` (tools pick syntax highlighting from the extension). */
export function stageFileName(path: string, tag: string, n: number): string {
  const base = path.slice(path.lastIndexOf('/') + 1);
  const dot = base.lastIndexOf('.');
  const stem = dot > 0 ? base.slice(0, dot) : base;
  const ext = dot > 0 ? base.slice(dot) : '';
  return `${stem}_${tag}_${String(n)}${ext}`;
}

function sameBytes(a: Uint8Array | undefined, b: Uint8Array | undefined): boolean {
  if (a === undefined || b === undefined) return a === b;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/** Reads a pipe to its end (so the tool never blocks on a full pipe); returns the byte count. */
async function drain(stream: AsyncIterable<Uint8Array>): Promise<number> {
  let bytes = 0;
  try {
    for await (const chunk of stream) bytes += chunk.length;
  } catch {
    // A pipe that breaks while the tool exits is irrelevant: the exit status decides.
  }
  return bytes;
}

/** Git CLI implementation of {@link MergeToolPort}. */
export class MergeToolCli implements MergeToolPort {
  readonly #ctx: RewriteContext;
  #counter = 0;

  constructor(ctx: RewriteContext) {
    this.#ctx = ctx;
  }

  #checkTool(tool: MergeToolCommand): Result<void> {
    if (
      typeof tool !== 'object' ||
      // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition -- untyped callers
      tool === null ||
      typeof tool.executable !== 'string' ||
      tool.executable.trim() === '' ||
      tool.executable.includes('\0') ||
      !Array.isArray(tool.args) ||
      tool.args.some((a) => typeof a !== 'string' || a.includes('\0'))
    ) {
      return err(invalidArgument('mergeTool', 'The merge tool command is invalid.'));
    }
    return ok(undefined);
  }

  async #stageBytes(
    repo: RepositoryInfo,
    stage: StageInfo | undefined,
    o?: CallOptions,
  ): AsyncResult<Uint8Array> {
    if (stage === undefined) return ok(new Uint8Array());
    const r = await this.#ctx.pool(repo).read(stage.oid, {
      ...(o?.signal === undefined ? {} : { signal: o.signal }),
      maxBytes: mergeToolMaxBytes,
    });
    if (!r.ok) return r;
    if (r.value.truncated || r.value.body.length < r.value.size) {
      return err(
        engineError(
          'PreconditionFailed',
          'mergeToolTooLarge',
          'The file is too large for the merge tool.',
          {
            reason: 'mergeToolUnsupported',
          },
        ),
      );
    }
    return ok(r.value.body);
  }

  async launch(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    tool: MergeToolCommand,
    o?: CallOptions,
  ): AsyncResult<MergeToolResult> {
    const checked = checkPaths([path]);
    if (!checked.ok) return checked;
    const toolOk = this.#checkTool(tool);
    if (!toolOk.ok) return toolOk;
    const spawner = this.#ctx.deps.spawner;
    if (spawner === undefined) {
      return err(
        engineError('Unsupported', 'mergeToolUnavailable', 'This host cannot start merge tools.'),
      );
    }
    const worktree = repo.worktree;
    if (worktree === null) {
      return err(engineError('PreconditionFailed', 'bare', 'A bare repository has no worktree.'));
    }
    const listed = await this.#ctx.conflicts(repo, [path], o);
    if (!listed.ok) return listed;
    const entry: ConflictEntry | undefined = listed.value.find((e) => e.path === path);
    if (entry === undefined) {
      return err(
        engineError('NotFound', 'notConflicted', 'The path {path} has no conflict.', undefined, {
          path,
        }),
      );
    }
    if (entry.type !== 'file' || entry.ours === undefined || entry.theirs === undefined) {
      return err(
        engineError(
          'PreconditionFailed',
          'mergeToolUnsupported',
          'A merge tool can only merge two versions of a file.',
          { reason: 'mergeToolUnsupported', kind: entry.kind, type: entry.type },
        ),
      );
    }
    const base = await this.#stageBytes(repo, entry.base, o);
    if (!base.ok) return base;
    const local = await this.#stageBytes(repo, entry.ours, o);
    if (!local.ok) return local;
    const remote = await this.#stageBytes(repo, entry.theirs, o);
    if (!remote.ok) return remote;

    const n = ++this.#counter;
    const dir = this.#ctx.gitDirFile(repo, 'git-averse', 'mergetool', String(n));
    const merged = this.#ctx.path.join(worktree, ...path.split('/'));
    const files: MergeToolFiles = {
      BASE: this.#ctx.path.join(dir, stageFileName(path, 'BASE', n)),
      LOCAL: this.#ctx.path.join(dir, stageFileName(path, 'LOCAL', n)),
      REMOTE: this.#ctx.path.join(dir, stageFileName(path, 'REMOTE', n)),
      MERGED: merged,
    };
    try {
      const made = await this.#ctx.fs.mkdirp(dir, o);
      if (!made.ok) return made;
      for (const [file, bytes] of [
        [files.BASE, base.value],
        [files.LOCAL, local.value],
        [files.REMOTE, remote.value],
      ] as const) {
        const w = await this.#ctx.fs.writeFileAtomic(file, bytes, o);
        if (!w.ok) return w;
      }
      const beforeRead = await this.#ctx.fs.readFile(merged);
      const before = beforeRead.ok ? beforeRead.value : undefined;
      const stop = aborted(o);
      if (stop !== undefined) return stop;
      const child = spawner.spawn(
        {
          executable: tool.executable,
          args: expandToolArgs(tool.args, files),
          cwd: worktree,
          env: this.#ctx.deps.installation.env,
          stdin: 'ignore',
          windowsHide: false,
        },
        o,
      );
      if (!child.ok) return child;
      const handle = child.value;
      const release =
        o?.signal === undefined
          ? undefined
          : onAbort(o.signal, () => {
              handle.kill('tree');
            });
      const [exit] = await Promise.all([handle.exit, drain(handle.stdout), drain(handle.stderr)]);
      release?.release();
      if (o?.signal?.aborted === true) return err(abortReason(o.signal));
      let resolved: boolean;
      if (tool.trustExitCode === true) {
        resolved = exit.code === 0;
      } else {
        const afterRead = await this.#ctx.fs.readFile(merged);
        resolved = afterRead.ok && !sameBytes(before, afterRead.value);
      }
      return ok({ exitCode: exit.code, resolved });
    } finally {
      const rm = await this.#ctx.fs.remove(dir, { recursive: true });
      if (!rm.ok) this.#ctx.logger.warn('rewrite.mergeTool.cleanupFailed', { code: rm.error.code });
    }
  }
}
