/**
 * `GitCommand`: the immutable, fully resolved description of one git invocation, and the
 * run-time validation the executor applies to every command it receives.
 */
import { AppError, REDACTED, err, ok, redact, type Result, type Secret } from '@git-averse/kernel';

import { isAllowedConfigKey, pinnedConfig } from './config-keys.js';
import { isAllowlistedEnvKey, pinnedEnv, readOnlyEnv, traceEnv } from './env.js';
import {
  forbiddenOptionsFor,
  isGitSubcommand,
  optionNameOf,
  subcommandTokens,
  type GitSubcommand,
} from './subcommands.js';

/**
 * What happens when the caller aborts a command that is already running (architecture.md §12).
 * A queued command is always dropped without spawning.
 *
 * - `kill`: the process tree is killed and the call returns `Cancelled` (reads, network).
 * - `cooperative`: the process gets a graceful termination request; the outcome is `Cancelled`
 *   unless it finished successfully anyway.
 * - `queued-only`: the process runs to completion and the call returns its real outcome
 *   (local writes: interrupting them could leave the repository half-updated).
 */
export type CancelMode = 'kill' | 'cooperative' | 'queued-only';

/** A string that is statically known not to be a {@link Secret}. */
export type NonSecret<T extends string> = T extends Secret ? never : T;

/** One fully built git invocation. Immutable; produced by `GitCommandBuilder.build()`. */
export interface GitCommand {
  readonly executable: string;
  /** Complete argv after the executable. */
  readonly args: readonly string[];
  readonly cwd?: string;
  /** Complete child environment (allowlisted inherited ∪ extras ∪ pinned). */
  readonly env: Readonly<Record<string, string>>;
  /** Bytes written to stdin, which is then closed. */
  readonly stdin?: Uint8Array;
  /** Execution deadline in ms from spawn; `Infinity` for none. */
  readonly timeoutMs: number;
  /** Exit codes that count as success. */
  readonly expectedExit: readonly number[];
  readonly readOnly: boolean;
  /** `['git', ...args]` with credentials redacted, for logs and error details. */
  readonly redactedArgv: readonly string[];
  /** Additive: the subcommand (for metrics, classification and validation). */
  readonly subcommand: GitSubcommand;
  /** Additive: repository the command runs in (per-repository scheduling quota). */
  readonly repoId?: string;
  /** Additive: behaviour when the caller aborts while the process runs. */
  readonly cancellable: CancelMode;
  /** Additive: stdin stays open for the caller to write (`cat-file --batch-command`). */
  readonly interactiveStdin: boolean;
  /** Additive: `--progress` was requested (stderr carries progress lines). */
  readonly progress: boolean;
  /** Additive: names of the variables explicitly passed with `env()` (they bypass the allowlist). */
  readonly extraEnvKeys: readonly string[];
  /**
   * Additive: the installation's trace opt-in was on, so inherited `GIT_TRACE*` variables may
   * be present and `GIT_TRACE_REDACT=1` must be.
   */
  readonly inheritTrace?: boolean;
  /** Additive: `git --version` text of the installation, copied into error details. */
  readonly gitVersion?: string;
  /** Additive: set when the builder refused a value; the executor returns it without spawning. */
  readonly rejected?: AppError;
}

/** `redact` specialised to strings. */
export function redactArg(s: string): string {
  const r = redact(s);
  return typeof r === 'string' ? r : REDACTED;
}

/** True when `s` contains a registered `Secret` or a credential pattern `redact` removes. */
export function containsSecret(s: string): boolean {
  return redactArg(s) !== s;
}

/** An `InvalidArgument` error about a git command. */
export function invalidCommand(
  key: string,
  fallback: string,
  params: Readonly<Record<string, string | number>> = {},
  details: Readonly<Record<string, unknown>> = {},
): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: { key: `error.gitCommand.${key}`, fallback, params },
    details,
  });
}

const pinnedConfigText: ReadonlySet<string> = new Set(pinnedConfig.map(([k, v]) => `${k}=${v}`));

/**
 * Re-checks a command at run time (it is an interface: anyone can construct one): it must not
 * be `rejected`; the subcommand must be allowlisted and present in `args`; every `-c` before it
 * pinned or allowlisted; no NUL anywhere; no credential in argv or in extra env values; env
 * keys only from the allowlist, the pinned set or the declared extras; `GIT_TRACE*` only with
 * the trace opt-in, which also requires `GIT_TRACE_REDACT=1`.
 *
 * @returns Err with `InvalidArgument` naming the first violation.
 */
export function validateCommand(cmd: GitCommand): Result<GitCommand> {
  if (cmd.rejected !== undefined) return err(cmd.rejected);
  if (!isGitSubcommand(cmd.subcommand)) {
    return err(
      invalidCommand('subcommand', 'The git subcommand "{name}" is not allowed.', {
        name: String(cmd.subcommand),
      }),
    );
  }
  const tokens = subcommandTokens(cmd.subcommand);
  const subAt = findRun(cmd.args, tokens);
  if (subAt < 0) {
    return err(
      invalidCommand('subcommandMissing', 'The git arguments do not name the subcommand.'),
    );
  }
  for (let i = 0; i < subAt; i++) {
    const a = cmd.args[i] ?? '';
    if (a === '-c') {
      const kv = cmd.args[i + 1] ?? '';
      const key = kv.slice(0, Math.max(0, kv.indexOf('=')));
      if (!pinnedConfigText.has(kv) && !isAllowedConfigKey(key)) {
        return err(
          invalidCommand('configKey', 'The git configuration key "{key}" is not allowed.', {
            key: key === '' ? kv : key,
          }),
        );
      }
      i++;
    } else if (a !== '--no-pager' && a !== '--literal-pathspecs') {
      return err(
        invalidCommand('globalOption', 'The global git option "{option}" is not allowed.', {
          option: redactArg(a),
        }),
      );
    }
  }
  // Options of the subcommand itself, up to the first positional marker (after it, "-x" is data).
  const forbidden = forbiddenOptionsFor(cmd.subcommand);
  for (let i = subAt + tokens.length; i < cmd.args.length && forbidden.size > 0; i++) {
    const a = cmd.args[i] ?? '';
    if (a === '--' || a === '--end-of-options') break;
    if (a.startsWith('-') && forbidden.has(optionNameOf(a))) {
      return err(
        invalidCommand('optionDangerous', 'The option {name} is not allowed.', {
          name: optionNameOf(a),
        }),
      );
    }
  }
  for (const a of cmd.args) {
    if (a.includes('\0')) {
      return err(invalidCommand('nul', 'A git argument contains a NUL character.'));
    }
    if (containsSecret(a)) {
      return err(
        invalidCommand('secretInArgv', 'A credential must never be passed in git arguments.'),
      );
    }
  }
  const extras = new Set(cmd.extraEnvKeys);
  const trace = cmd.inheritTrace === true;
  if (trace && cmd.env['GIT_TRACE_REDACT'] !== traceEnv['GIT_TRACE_REDACT']) {
    return err(
      invalidCommand('traceRedact', 'Git tracing requires GIT_TRACE_REDACT={value}.', {
        value: traceEnv['GIT_TRACE_REDACT'] ?? '1',
      }),
    );
  }
  for (const [k, v] of Object.entries(cmd.env)) {
    if (k.includes('\0') || k.includes('=') || v.includes('\0')) {
      return err(invalidCommand('envSyntax', 'An environment variable for git is malformed.'));
    }
    const pinned = k in pinnedEnv || k in readOnlyEnv || (trace && k in traceEnv);
    if (extras.has(k)) {
      if (containsSecret(v)) {
        return err(
          invalidCommand(
            'secretInEnv',
            'A credential must never be passed in the git environment.',
            {
              name: k,
            },
          ),
        );
      }
      continue;
    }
    // The command does not record its platform; a name allowed on either rule set is accepted
    // (Windows matching is the case-insensitive superset of the POSIX one).
    const policy = { inheritTrace: trace };
    if (
      !pinned &&
      !isAllowlistedEnvKey(k, 'linux', policy) &&
      !isAllowlistedEnvKey(k, 'win32', policy)
    ) {
      return err(
        invalidCommand('envKey', 'The environment variable {name} may not be passed to git.', {
          name: k,
        }),
      );
    }
  }
  return ok(cmd);
}

/** Index of the first occurrence of `run` as a contiguous sequence in `args`, or -1. */
function findRun(args: readonly string[], run: readonly string[]): number {
  outer: for (let i = 0; i + run.length <= args.length; i++) {
    for (let j = 0; j < run.length; j++) if (args[i + j] !== run[j]) continue outer;
    return i;
  }
  return -1;
}
