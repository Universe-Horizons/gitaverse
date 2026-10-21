/**
 * `SshKeyService`: list `~/.ssh` keys, generate key pairs with `ssh-keygen`, detect SSH agents.
 *
 * Nothing here configures ssh: `GIT_SSH_COMMAND` (and every other variable of the host) is passed
 * through to children untouched and only reported by `agentStatus`.
 */
import { randomBytes } from 'node:crypto';

import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type { EnvPort, FileSystemPort, ProcessSpawnerPort } from '@git-averse/ports';

import { abortedErr } from './abort.js';
import { createTempAskpass, PASSPHRASE_VARIABLE, type AskpassFactory } from './askpass.js';
import { runToCompletion, withoutVariables, type Captured } from './run.js';
import { describeKey, joinNative, listSshKeys } from './ssh-keys.js';
import type { AgentKey, SshAgentInfo, SshAgentStatus, SshKeyInfo, SshKeySpec } from './types.js';

/** What {@link SshKeyService} is built from. */
export interface SshKeyServiceDeps {
  readonly spawner: ProcessSpawnerPort;
  readonly env: EnvPort;
  readonly fs: FileSystemPort;
  /** Enforces `o.timeoutMs` (failing with `Timeout`); without it the spawner enforces it. */
  readonly clock?: TimerSource;
}

/** Options of {@link SshKeyService}. */
export interface SshKeyServiceOptions {
  /** Default `ssh-keygen`. */
  readonly sshKeygen?: string;
  /** Default `ssh-add`. */
  readonly sshAdd?: string;
  /** Replaces the temporary askpass script creation (tests). */
  readonly askpass?: AskpassFactory;
}

const invalid = (field: string, why: string): AppError =>
  AppError.create({
    code: 'InvalidArgument',
    message: {
      key: 'error.ssh.invalidSpec',
      fallback: 'Cannot create an SSH key: {field} {why}.',
      params: { field, why },
    },
    details: { field },
  });

const NAME = /^[\p{L}\p{N}][\p{L}\p{N}._ -]*[\p{L}\p{N}_-]$|^[\p{L}\p{N}]$/u;
const CONTROL = /[\p{Cc}\u2028\u2029]/u;
const MIN_PASSPHRASE = 5;
const MAX_PASSPHRASE = 1024;

/** Validates a spec and resolves defaults; the Err names the offending field. */
export function resolveKeySpec(spec: SshKeySpec): Result<{
  readonly type: 'ed25519' | 'rsa' | 'ecdsa';
  readonly bits: number | undefined;
  readonly name: string;
  readonly comment: string | undefined;
}> {
  const type: string = spec.type ?? 'ed25519';
  if (type !== 'ed25519' && type !== 'rsa' && type !== 'ecdsa') {
    return err(invalid('type', 'is not supported'));
  }
  let bits: number | undefined;
  if (type === 'rsa') {
    bits = spec.bits ?? 3072;
    if (!Number.isInteger(bits) || bits < 2048 || bits > 16384) {
      return err(invalid('bits', 'must be a whole number between 2048 and 16384 for RSA'));
    }
  } else if (type === 'ecdsa') {
    bits = spec.bits ?? 256;
    if (bits !== 256 && bits !== 384 && bits !== 521) {
      return err(invalid('bits', 'must be 256, 384 or 521 for ECDSA'));
    }
  }
  const name = spec.name ?? `id_${type}`;
  if (name.length > 100 || !NAME.test(name) || name.includes('..') || name.endsWith('.pub')) {
    return err(
      invalid(
        'name',
        'must be a plain file name of letters, digits, dot, dash, underscore or space',
      ),
    );
  }
  const comment = spec.comment;
  if (comment !== undefined && (comment.length > 256 || CONTROL.test(comment))) {
    return err(invalid('comment', 'must be a single line of at most 256 characters'));
  }
  const pass = spec.passphrase;
  if (pass !== undefined && pass !== '') {
    if (pass.length < MIN_PASSPHRASE || pass.length > MAX_PASSPHRASE || CONTROL.test(pass)) {
      return err(
        invalid(
          'passphrase',
          `must be ${String(MIN_PASSPHRASE)} to ${String(MAX_PASSPHRASE)} characters without line breaks`,
        ),
      );
    }
  }
  return ok({ type, bits, name, comment });
}

/** Parses `ssh-add -l` output; lines that do not look like identities are skipped. */
export function parseAgentList(text: string): AgentKey[] {
  const keys: AgentKey[] = [];
  for (const line of text.split(/\r?\n/)) {
    const m = /^(\d+)\s+(\S+)\s+(.*)\s+\(([A-Za-z0-9-]+)\)\s*$/.exec(line);
    if (m === null) continue;
    keys.push({
      bits: Number(m[1]),
      fingerprint: m[2] ?? '',
      comment: m[3] ?? '',
      type: m[4] ?? '',
    });
  }
  return keys;
}

const isStop = (code: string): boolean => code === 'Cancelled' || code === 'Timeout';

/** SSH keys and agents of the current user. */
export class SshKeyService {
  readonly #deps: SshKeyServiceDeps;
  readonly #opts: SshKeyServiceOptions;

  constructor(deps: SshKeyServiceDeps, opts: SshKeyServiceOptions = {}) {
    this.#deps = deps;
    this.#opts = opts;
  }

  /** Key pairs with a usable `.pub` file in `~/.ssh`, sorted by name. */
  list(o?: CallOptions): AsyncResult<readonly SshKeyInfo[]> {
    return listSshKeys(this.#deps.fs, this.#deps.env, o);
  }

  /**
   * Generates a key pair in `~/.ssh` with `ssh-keygen`.
   *
   * The pair is created under a hidden staging name and moved into place only when ssh-keygen
   * succeeded, so a failure or cancellation leaves `~/.ssh` as it was. Under `overwrite` the old
   * pair is renamed aside, put back if moving the new pair fails, and deleted on success. A passphrase reaches
   * ssh-keygen through a temporary askpass script (`SSH_ASKPASS_REQUIRE=force`, OpenSSH 8.4+),
   * never through argv.
   *
   * @returns Err with `InvalidArgument` (bad spec), `WouldOverwrite` (pair exists and no
   * `overwrite`), `NotFound` (no ssh-keygen), `Io`, `Cancelled`, `Timeout`.
   */
  async generate(spec: SshKeySpec, o?: CallOptions): AsyncResult<SshKeyInfo> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const resolved = resolveKeySpec(spec);
    if (!resolved.ok) return resolved;
    const { type, bits, name, comment } = resolved.value;
    const { fs, env } = this.#deps;
    const dir = joinNative(env.platform, env.homeDir, '.ssh');
    const finalPath = joinNative(env.platform, dir, name);
    const finalPub = `${finalPath}.pub`;
    if (spec.overwrite !== true) {
      for (const p of [finalPath, finalPub]) {
        const st = await fs.stat(p, o);
        if (!st.ok) return st;
        if (st.value !== null) {
          return err(
            AppError.create({
              code: 'WouldOverwrite',
              message: {
                key: 'error.ssh.exists',
                fallback: 'An SSH key named {name} already exists.',
                params: { name },
              },
              details: { path: p },
            }),
          );
        }
      }
    }
    const made = await fs.mkdirp(dir, o);
    if (!made.ok) return made;

    const stagingPath = joinNative(
      env.platform,
      dir,
      `.${name}.new-${randomBytes(6).toString('hex')}`,
    );
    const stagingPub = `${stagingPath}.pub`;
    const cleanup = async (): Promise<void> => {
      for (const p of [stagingPath, stagingPub])
        await fs.remove(p, { recursive: false }).catch(() => undefined);
    };

    const passphrase =
      spec.passphrase !== undefined && spec.passphrase !== '' ? spec.passphrase : undefined;
    const childEnv = withoutVariables(
      env.inherited,
      [PASSPHRASE_VARIABLE],
      env.platform === 'win32',
    );
    let askpassDispose: (() => Promise<void>) | undefined;
    if (passphrase !== undefined) {
      const factory = this.#opts.askpass ?? createTempAskpass;
      const script = await factory(env.tmpDir, env.platform);
      if (!script.ok) return script;
      const created = script.value;
      askpassDispose = () => created.dispose();
      childEnv['SSH_ASKPASS'] = script.value.path;
      childEnv['SSH_ASKPASS_REQUIRE'] = 'force';
      childEnv['DISPLAY'] ??= ':0';
      childEnv[PASSPHRASE_VARIABLE] = passphrase;
    }
    const args = ['-q', '-t', type];
    if (bits !== undefined) args.push('-b', String(bits));
    args.push('-C', comment ?? '', '-f', stagingPath);
    if (passphrase === undefined) args.push('-N', '');

    try {
      const run = await runToCompletion(
        {
          spawner: this.#deps.spawner,
          clock: this.#deps.clock,
          executable: this.#opts.sshKeygen ?? 'ssh-keygen',
          args,
          env: childEnv,
          stdin: new Uint8Array(0),
        },
        o,
      );
      if (!run.ok) {
        await cleanup();
        return run;
      }
      if (run.value.code !== 0) {
        await cleanup();
        return err(failure('ssh-keygen', run.value, args));
      }
      // Under `overwrite`, the existing pair is set aside first and put back on any failure, so
      // the user never ends up with neither the old key nor the new one.
      const backups: (readonly [backup: string, original: string])[] = [];
      const restore = async (): Promise<void> => {
        for (const [backup, original] of backups.reverse())
          await fs.rename(backup, original).catch(() => undefined);
      };
      if (spec.overwrite === true) {
        for (const [original, suffix] of [
          [finalPath, ''],
          [finalPub, '.pub'],
        ] as const) {
          const st = await fs.stat(original);
          const backup = `${stagingPath}.old${suffix}`;
          const set = !st.ok
            ? st
            : st.value === null
              ? ok(null)
              : await fs.rename(original, backup);
          if (!set.ok) {
            await restore();
            await cleanup();
            return set;
          }
          if (st.ok && st.value !== null) backups.push([backup, original]);
        }
      }
      const moved = await fs.rename(stagingPath, finalPath);
      if (!moved.ok) {
        await restore();
        await cleanup();
        return moved;
      }
      const movedPub = await fs.rename(stagingPub, finalPub);
      if (!movedPub.ok) {
        // Do not leave a private key without its public half behind.
        await fs.remove(finalPath, { recursive: false }).catch(() => undefined);
        await restore();
        await cleanup();
        return movedPub;
      }
      for (const [backup] of backups) {
        await fs.remove(backup, { recursive: false }).catch(() => undefined);
      }
      const described = await describeKey(fs, env.platform, dir, name);
      if (!described.ok) return described;
      if (described.value === undefined) {
        return err(
          AppError.create({
            code: 'Io',
            message: {
              key: 'error.ssh.noKey',
              fallback: 'ssh-keygen did not produce a readable key.',
            },
            details: { path: finalPub },
          }),
        );
      }
      return ok(described.value);
    } finally {
      await askpassDispose?.();
    }
  }

  /**
   * Looks for running SSH agents: `SSH_AUTH_SOCK` agents everywhere, the Windows OpenSSH agent
   * (service or named pipe) and Pageant on Windows. Never fails because an agent is missing;
   * only cancellation is an error.
   */
  async agentStatus(o?: CallOptions): AsyncResult<SshAgentStatus> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const { env } = this.#deps;
    const agents: SshAgentInfo[] = [];
    const sock = env.get('SSH_AUTH_SOCK');
    if (sock !== undefined && sock !== '') {
      const info = await this.#socketAgent(
        sock,
        env.platform === 'win32' ? 'windows-openssh' : 'ssh-agent',
        o,
      );
      if (!info.ok) return info;
      agents.push(info.value);
    } else if (env.platform === 'win32') {
      const info = await this.#windowsOpenSsh(o);
      if (!info.ok) return info;
      agents.push(info.value);
    }
    const gitSsh = env.get('GIT_SSH');
    const usesPlink =
      gitSsh !== undefined && /(?:^|[\\/])(?:tortoise)?plink(?:\.exe)?$/i.test(gitSsh.trim());
    if (env.platform === 'win32') {
      const pageant = await this.#pageant(o);
      if (!pageant.ok) return pageant;
      if (pageant.value !== undefined) agents.push(pageant.value);
    }
    const command = env.get('GIT_SSH_COMMAND');
    return ok({
      platform: env.platform,
      agents,
      available: agents.some((a) => a.running),
      ...(command === undefined || command === '' ? {} : { gitSshCommand: command }),
      usesPlink,
    });
  }

  #run(
    executable: string,
    args: readonly string[],
    o: CallOptions | undefined,
  ): AsyncResult<Captured> {
    return runToCompletion(
      {
        spawner: this.#deps.spawner,
        clock: this.#deps.clock,
        executable,
        args,
        env: { ...this.#deps.env.inherited, LC_ALL: 'C' },
        stdin: new Uint8Array(0),
      },
      o,
    );
  }

  /** `ssh-add -l`: keys when it worked, `null` when it could not be run, `false` when no agent answered. */
  async #listAgent(o: CallOptions | undefined): AsyncResult<readonly AgentKey[] | null | false> {
    const run = await this.#run(this.#opts.sshAdd ?? 'ssh-add', ['-l', '-E', 'sha256'], o);
    if (!run.ok) return isStop(run.error.code) || run.error.code !== 'NotFound' ? run : ok(null);
    if (run.value.code === 0) return ok(parseAgentList(run.value.stdout));
    if (run.value.code === 1) return ok([]); // agent reachable, no identities
    return ok(false);
  }

  async #socketAgent(
    socket: string,
    kind: 'ssh-agent' | 'windows-openssh',
    o: CallOptions | undefined,
  ): AsyncResult<SshAgentInfo> {
    const st = await this.#deps.fs.stat(socket, o);
    if (!st.ok && isStop(st.error.code)) return st;
    const exists = st.ok && st.value !== null;
    if (!exists && this.#deps.env.platform !== 'win32') {
      return ok({ kind, running: false, socket, keys: null });
    }
    const keys = await this.#listAgent(o);
    if (!keys.ok)
      return isStop(keys.error.code) ? keys : ok({ kind, running: exists, socket, keys: null });
    if (keys.value === false) return ok({ kind, running: false, socket, keys: null });
    return ok({ kind, running: true, socket, keys: keys.value });
  }

  async #windowsOpenSsh(o: CallOptions | undefined): AsyncResult<SshAgentInfo> {
    const listed = await this.#listAgent(o);
    if (!listed.ok && isStop(listed.error.code)) return listed;
    // Any other failure to run ssh-add leaves the identities unknown; it is not an error.
    const keys = listed.ok ? listed : ok(null);
    const service = await this.#serviceState(o);
    if (!service.ok) return service;
    const kind = 'windows-openssh';
    if (Array.isArray(keys.value)) {
      return ok({ kind, running: true, keys: keys.value, service: service.value });
    }
    // `null`: ssh-add is missing, so the service state is all there is; `false`: nothing answered.
    return ok({
      kind,
      running: keys.value === null && service.value === 'running',
      keys: null,
      service: service.value,
    });
  }

  async #serviceState(
    o: CallOptions | undefined,
  ): AsyncResult<NonNullable<SshAgentInfo['service']>> {
    const run = await this.#run('sc.exe', ['query', 'ssh-agent'], o);
    if (!run.ok) return isStop(run.error.code) ? run : ok('unknown');
    const out = run.value.stdout + run.value.stderr;
    if (/STATE\s*:\s*\d+\s+RUNNING/i.test(out)) return ok('running');
    if (/STATE\s*:\s*\d+\s+(?:STOPPED|STOP_PENDING|PAUSED)/i.test(out)) return ok('stopped');
    if (/1060|does not exist/i.test(out)) return ok('not-installed');
    return ok('unknown');
  }

  async #pageant(o: CallOptions | undefined): AsyncResult<SshAgentInfo | undefined> {
    const run = await this.#run(
      'tasklist.exe',
      ['/FI', 'IMAGENAME eq pageant.exe', '/FO', 'CSV', '/NH'],
      o,
    );
    if (!run.ok) return isStop(run.error.code) ? run : ok(undefined);
    return /"pageant\.exe"/i.test(run.value.stdout)
      ? ok({ kind: 'pageant', running: true, keys: null })
      : ok(undefined);
  }
}

function failure(program: string, run: Captured, args: readonly string[]): AppError {
  return AppError.create({
    code: 'Io',
    message: { key: 'error.ssh.failed', fallback: '{program} failed.', params: { program } },
    details: {
      ...(run.code === null ? {} : { exitCode: run.code }),
      ...(run.signal === null ? {} : { signal: run.signal }),
      command: args,
      stderrTail: run.stderr,
    },
  });
}
