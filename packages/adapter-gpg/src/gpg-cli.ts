/**
 * `GpgPort` over the `gpg` command line, run through a `ProcessSpawnerPort`.
 */
import {
  AppError,
  abortReason,
  err,
  linkSignals,
  ok,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type {
  ChildProcessHandle,
  EnvPort,
  GpgKey,
  GpgKeySpec,
  GpgPort,
  ProcessSpawnerPort,
} from '@git-averse/ports';

import { parseColons } from './colons.js';

/** Options of {@link GpgCli}. */
export interface GpgCliOptions {
  /** Executable name or absolute path; default `gpg`. */
  readonly program?: string;
  /** Keyring directory; passed as `GNUPGHOME` to the child. Absent: gpg's own default. */
  readonly homeDir?: string;
  /**
   * Clock used to enforce `o.timeoutMs` (the call then fails with `Timeout`). Without a clock
   * `timeoutMs` is handed to the spawner, whose kill surfaces as `Io`.
   */
  readonly clock?: TimerSource;
}

/** Output kept per stream; more makes the call fail instead of exhausting memory. */
const MAX_STDOUT_BYTES = 64 * 1024 * 1024;
const MAX_STDERR_BYTES = 256 * 1024;

/** Variables this adapter sets itself; inherited values (any casing on Windows) are replaced. */
const OWN_VARIABLES = ['LC_ALL', 'GNUPGHOME'] as const;

const decoder = new TextDecoder('utf-8', { fatal: false });
const encoder = new TextEncoder();

interface Captured {
  readonly stdout: string;
  readonly stderr: string;
  readonly code: number | null;
  readonly signal: string | null;
}

async function drain(stream: AsyncIterable<Uint8Array>, limit: number, onOverflow: () => void) {
  const chunks: Uint8Array[] = [];
  let total = 0;
  let overflow = false;
  for await (const chunk of stream) {
    if (overflow) continue;
    total += chunk.length;
    if (total > limit) {
      overflow = true;
      onOverflow();
      continue;
    }
    chunks.push(chunk);
  }
  const bytes = new Uint8Array(total > limit ? 0 : total);
  let at = 0;
  for (const c of chunks) {
    bytes.set(c, at);
    at += c.length;
  }
  return { text: decoder.decode(bytes), overflow };
}

function errorOf(
  code: 'NotFound' | 'Io' | 'InvalidArgument' | 'ParseError',
  key: string,
  fallback: string,
  details: Record<string, unknown> = {},
  cause?: unknown,
): AppError {
  return AppError.create({
    code,
    message: { key, fallback },
    details,
    ...(cause === undefined ? {} : { cause }),
  });
}

function invalid(field: string, why: string): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: 'error.gpg.invalidSpec',
      fallback: 'Cannot create a key: {field} {why}.',
      params: { field, why },
    },
    details: { field },
  });
}

/** The error for an aborted signal (`Cancelled`, or the `Timeout` it carries). */
function abortedError(signal: AbortSignal | undefined): AppError | undefined {
  return signal?.aborted === true ? abortReason(signal) : undefined;
}

/**
 * The options handed to the spawner: the linked signal, the caller's priority and correlation
 * id, and `timeoutMs` only when this adapter does not enforce it itself.
 */
function childOptions(
  o: CallOptions | undefined,
  signal: AbortSignal,
  forwardTimeout: boolean,
): CallOptions {
  return {
    signal,
    ...(o?.priority === undefined ? {} : { priority: o.priority }),
    ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
    ...(forwardTimeout && o?.timeoutMs !== undefined ? { timeoutMs: o.timeoutMs } : {}),
  };
}

const hasLineBreak = (s: string): boolean => /[\r\n\0]/.test(s);

/**
 * Validates a key spec and renders the gpg batch parameter file, or the reason it is unusable.
 * The rendered text contains the passphrase: it is written to gpg's stdin and nowhere else.
 */
export function renderKeyParameters(spec: GpgKeySpec): Result<string> {
  const name = spec.name.trim();
  const email = spec.email.trim();
  const comment = spec.comment?.trim();
  if (name === '') return err(invalid('name', 'must not be empty'));
  if (email === '') return err(invalid('email', 'must not be empty'));
  for (const [field, value] of [
    ['name', name],
    ['email', email],
    ['comment', comment ?? ''],
  ] as const) {
    if (hasLineBreak(value)) return err(invalid(field, 'must be a single line'));
  }
  if (!/^[^\s@<>]+@[^\s@<>]+$/.test(email)) return err(invalid('email', 'is not an email address'));
  if (/[<>()]/.test(name)) return err(invalid('name', 'must not contain <, >, ( or )'));
  if (comment !== undefined && /[()]/.test(comment)) {
    return err(invalid('comment', 'must not contain ( or )'));
  }
  const days = spec.expiresInDays;
  if (
    days !== undefined &&
    days !== null &&
    (!Number.isInteger(days) || days < 1 || days > 36500)
  ) {
    return err(invalid('expiresInDays', 'must be a whole number of days between 1 and 36500'));
  }
  const pass = spec.passphrase;
  if (pass !== undefined) {
    if (pass === '' || hasLineBreak(pass) || pass !== pass.trim()) {
      return err(
        invalid('passphrase', 'must be non-empty, single-line and without surrounding whitespace'),
      );
    }
  }

  const algorithm = spec.algorithm ?? 'ed25519';
  const lines: string[] = [];
  switch (algorithm) {
    case 'ed25519':
      lines.push(
        'Key-Type: EDDSA',
        'Key-Curve: ed25519',
        'Key-Usage: sign',
        'Subkey-Type: ECDH',
        'Subkey-Curve: cv25519',
        'Subkey-Usage: encrypt',
      );
      break;
    case 'rsa3072':
    case 'rsa4096': {
      const bits = algorithm === 'rsa3072' ? '3072' : '4096';
      lines.push(
        'Key-Type: RSA',
        `Key-Length: ${bits}`,
        'Key-Usage: sign',
        'Subkey-Type: RSA',
        `Subkey-Length: ${bits}`,
        'Subkey-Usage: encrypt',
      );
      break;
    }
    default:
      return err(invalid('algorithm', 'is not supported'));
  }
  lines.push(`Name-Real: ${name}`);
  if (comment !== undefined && comment !== '') lines.push(`Name-Comment: ${comment}`);
  lines.push(`Name-Email: ${email}`);
  lines.push(`Expire-Date: ${days === undefined || days === null ? '0' : `${String(days)}d`}`);
  lines.push(pass === undefined ? '%no-protection' : `Passphrase: ${pass}`);
  lines.push('%commit', '');
  return ok(lines.join('\n'));
}

/**
 * {@link GpgPort} over the `gpg` command line.
 *
 * Every call spawns `gpg` with `--batch --no-tty` through the {@link ProcessSpawnerPort}; the
 * child environment is the host's inherited environment plus `LC_ALL=C` (stable messages) and,
 * only when `homeDir` is set, `GNUPGHOME`. Key parameters (including a passphrase) travel on
 * stdin, never in argv.
 *
 * Cancellation: `o.signal` kills the running gpg and the call fails with `Cancelled` (or the
 * `Timeout` the abort reason carries). `o.timeoutMs` bounds each gpg invocation separately
 * (`generateKey` runs two) and fails with `Timeout` when a `clock` was injected.
 */
export class GpgCli implements GpgPort {
  readonly #spawner: ProcessSpawnerPort;
  readonly #env: EnvPort;
  readonly #program: string;
  readonly #homeDir: string | undefined;
  readonly #clock: TimerSource | undefined;

  constructor(spawner: ProcessSpawnerPort, env: EnvPort, opts: GpgCliOptions = {}) {
    this.#spawner = spawner;
    this.#env = env;
    this.#program = opts.program ?? 'gpg';
    this.#homeDir = opts.homeDir;
    this.#clock = opts.clock;
  }

  async listSecretKeys(o?: CallOptions): AsyncResult<readonly GpgKey[]> {
    return this.#list(undefined, o);
  }

  async generateKey(spec: GpgKeySpec, o?: CallOptions): AsyncResult<GpgKey> {
    const params = renderKeyParameters(spec);
    if (!params.ok) return params;
    const args = ['--batch', '--no-tty', '--status-fd', '1'];
    if (spec.passphrase !== undefined) args.push('--pinentry-mode', 'loopback');
    args.push('--gen-key');
    const run = await this.#run(args, o, encoder.encode(params.value));
    if (!run.ok) return run;
    const created = /^\[GNUPG:\] KEY_CREATED \S+ ([0-9A-Fa-f]{16,64})\b/m.exec(run.value.stdout);
    const fingerprint = created?.[1];
    if (fingerprint === undefined) {
      return err(
        errorOf('Io', 'error.gpg.noKeyCreated', 'gpg did not report a created key.', {
          command: args,
          stderrTail: run.value.stderr,
        }),
      );
    }
    const listed = await this.#list(fingerprint, o);
    if (!listed.ok) return listed;
    const key = listed.value.find((k) => k.fingerprint.toUpperCase() === fingerprint.toUpperCase());
    if (key === undefined) {
      return err(
        errorOf('Io', 'error.gpg.keyMissing', 'The generated key was not found in the keyring.', {
          fingerprint,
        }),
      );
    }
    return ok(key);
  }

  async version(o?: CallOptions): AsyncResult<string | null> {
    const run = await this.#run(['--version'], o);
    if (!run.ok) return run.error.code === 'NotFound' ? ok(null) : run;
    const first = run.value.stdout.split(/\r?\n/, 1)[0] ?? '';
    const m = /^gpg(?:\.exe)?\s+\([^)]*\)\s+(\S+)/i.exec(first);
    const version = m?.[1] ?? first.trim();
    return version === ''
      ? err(errorOf('ParseError', 'error.gpg.version', 'Unexpected output of gpg --version.'))
      : ok(version);
  }

  async #list(fingerprint: string | undefined, o?: CallOptions): AsyncResult<readonly GpgKey[]> {
    const args = [
      '--batch',
      '--no-tty',
      '--with-colons',
      '--fixed-list-mode',
      '--fingerprint',
      '--list-secret-keys',
    ];
    if (fingerprint !== undefined) args.push(fingerprint);
    const run = await this.#run(args, o, undefined, true);
    if (!run.ok) return run;
    return parseColons(run.value.stdout);
  }

  /** The inherited environment with this adapter's own variables replaced, whatever their case. */
  #childEnv(): Record<string, string> {
    const env: Record<string, string> = {};
    const own: readonly string[] =
      this.#homeDir === undefined ? OWN_VARIABLES.slice(0, 1) : OWN_VARIABLES;
    const foldCase = this.#env.platform === 'win32';
    for (const [k, v] of Object.entries(this.#env.inherited)) {
      if (!own.includes(foldCase ? k.toUpperCase() : k)) env[k] = v;
    }
    env['LC_ALL'] = 'C';
    if (this.#homeDir !== undefined) env['GNUPGHOME'] = this.#homeDir;
    return env;
  }

  /**
   * Runs gpg to completion under the caller's signal and, with a clock, its deadline.
   * `emptyKeyringOk` maps the exit status old gpg versions use for "no secret keys" to success.
   */
  async #run(
    args: readonly string[],
    o: CallOptions | undefined,
    stdin?: Uint8Array,
    emptyKeyringOk = false,
  ): AsyncResult<Captured> {
    const deadline =
      this.#clock !== undefined && o?.timeoutMs !== undefined
        ? timeoutSignal(this.#clock, Math.max(0, o.timeoutMs))
        : undefined;
    const linked = linkSignals(o?.signal, deadline?.signal);
    try {
      const options = childOptions(o, linked.signal, deadline === undefined);
      return await this.#capture(args, options, stdin, emptyKeyringOk);
    } finally {
      linked.release();
      deadline?.release();
    }
  }

  async #capture(
    args: readonly string[],
    o: CallOptions,
    stdin: Uint8Array | undefined,
    emptyKeyringOk: boolean,
  ): AsyncResult<Captured> {
    const abortedNow = abortedError(o.signal);
    if (abortedNow !== undefined) return err(abortedNow);
    const spawned = this.#spawner.spawn(
      {
        executable: this.#program,
        args,
        env: this.#childEnv(),
        stdin: stdin ?? 'ignore',
        windowsHide: true,
      },
      o,
    );
    if (!spawned.ok) {
      const e = spawned.error;
      if (e.code === 'NotFound' || e.code === 'Cancelled' || e.code === 'Timeout') return spawned;
      return err(errorOf('Io', 'error.gpg.spawn', 'Could not start gpg.', { command: args }, e));
    }
    const child: ChildProcessHandle = spawned.value;
    const state = { overflow: false };
    const stop = (): void => {
      state.overflow = true;
      child.kill('tree');
    };
    try {
      const [out, errOut, exit] = await Promise.all([
        drain(child.stdout, MAX_STDOUT_BYTES, stop),
        drain(child.stderr, MAX_STDERR_BYTES, () => undefined),
        child.exit,
      ]);
      const abortedAfter = abortedError(o.signal);
      if (abortedAfter !== undefined) return err(abortedAfter);
      if (state.overflow) {
        return err(errorOf('Io', 'error.gpg.tooMuchOutput', 'gpg produced too much output.', {}));
      }
      const captured: Captured = {
        stdout: out.text,
        stderr: errOut.text,
        code: exit.code,
        signal: exit.signal,
      };
      if (exit.code === 0) return ok(captured);
      if (
        emptyKeyringOk &&
        out.text.trim() === '' &&
        /no secret key|secret key not available/i.test(errOut.text)
      ) {
        return ok({ ...captured, code: 0 });
      }
      return err(
        errorOf('Io', 'error.gpg.failed', 'gpg failed.', {
          ...(exit.code === null ? {} : { exitCode: exit.code }),
          ...(exit.signal === null ? {} : { signal: exit.signal }),
          command: args,
          stderrTail: errOut.text,
        }),
      );
    } catch (e: unknown) {
      // The port promises non-rejecting streams and exit; anything thrown here is an adapter
      // defect reported as Io with the cause attached rather than crashing the caller.
      return err(errorOf('Io', 'error.gpg.failed', 'gpg failed.', { command: args }, e));
    }
  }
}
