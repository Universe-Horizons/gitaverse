/**
 * `ConfigCli`: `ConfigPort` over `git config` (`--list -z --show-scope --show-origin`,
 * `--get`, scoped `set` and `--unset-all`).
 */
import type { ConfigEntry, RepositoryInfo } from '@git-averse/domain';
import { ConfigListParser } from '@git-averse/git-cli-parsers';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { ConfigPort, ConfigScope } from '@git-averse/ports';

import { validConfigKey } from './internal/args.js';
import {
  abortedResult,
  decodeText,
  engineErr,
  readCommand,
  runGit,
  writeCommand,
  type ReadContext,
} from './internal/context.js';

const scopes: ReadonlySet<string> = new Set<ConfigScope>(['local', 'global', 'worktree']);

/** Key names that hold credentials; their values must never travel in argv. */
const credentialKey =
  /(?:password|passwd|token|secret|^credential\.(?:.*\.)?(?:username|helper))$/i;

/** A missing system or global file is an empty scope, not a failure. */
const unreadableFile = 'unable to read config file';

/** Longest `stderrTail` an `AppError` carries. */
const stderrTailChars = 4096;

/**
 * Git configuration.
 *
 * - `list(repo)`: every entry with scope and origin. The `command` scope (the engine's own
 *   pinned `-c` overrides) is dropped. `list(null)` reads `--system` and `--global` separately
 *   (a missing file is an empty scope), so a repository around the process's working
 *   directory can never leak in.
 * - `get`: `config -z --get` (last value wins; exit 1 is `null`).
 * - `set`/`unset`: `config --local|--global|--worktree [--unset-all]`; a locked config file is
 *   `Io`; unsetting a missing key succeeds. Keys that look like credentials are refused
 *   (`InvalidArgument`), and the builder refuses any credential-looking value in argv.
 */
export class ConfigCli implements ConfigPort {
  readonly #ctx: ReadContext;

  constructor(ctx: ReadContext) {
    this.#ctx = ctx;
  }

  async list(repo: RepositoryInfo | null, o?: CallOptions): AsyncResult<readonly ConfigEntry[]> {
    const aborted = abortedResult(o);
    if (aborted !== undefined) return aborted;
    if (repo !== null) return this.#list(repo, undefined, o);
    const system = await this.#list(null, '--system', o);
    if (!system.ok) return system;
    const global = await this.#list(null, '--global', o);
    if (!global.ok) return global;
    return ok([...system.value, ...global.value]);
  }

  async get(repo: RepositoryInfo, key: string, o?: CallOptions): AsyncResult<string | null> {
    const bad = abortedResult(o) ?? validConfigKey(key);
    if (bad !== undefined) return bad;
    const b = readCommand(this.#ctx, repo)
      .sub('config')
      .flag('-z')
      .flag('--get')
      .arg(key)
      .expectExit(0, 1);
    const run = await runGit(this.#ctx, b, o);
    if (!run.ok) return run;
    if (run.value.exitCode === 1) return ok(null);
    const text = decodeText(run.value.stdout);
    return ok(text.endsWith('\0') ? text.slice(0, -1) : text);
  }

  async set(
    repo: RepositoryInfo,
    key: string,
    value: string,
    scope: ConfigScope,
    o?: CallOptions,
  ): AsyncResult<void> {
    const bad = abortedResult(o) ?? this.#checkWrite(key, scope);
    if (bad !== undefined) return bad;
    if (typeof value !== 'string' || value.includes('\0')) {
      return engineErr(
        'InvalidArgument',
        'config.value',
        'A configuration value must not contain NUL.',
      );
    }
    const b = writeCommand(this.#ctx, repo).sub('config').flag(`--${scope}`).arg(key).arg(value);
    const run = await runGit(this.#ctx, b, o);
    return run.ok ? ok(undefined) : err(lockedAsIo(run.error));
  }

  async unset(
    repo: RepositoryInfo,
    key: string,
    scope: ConfigScope,
    o?: CallOptions,
  ): AsyncResult<void> {
    const bad = abortedResult(o) ?? this.#checkWrite(key, scope);
    if (bad !== undefined) return bad;
    const b = writeCommand(this.#ctx, repo)
      .sub('config')
      .flag(`--${scope}`)
      .flag('--unset-all')
      .arg(key)
      // 5: the key was not set, which is what the caller wants.
      .expectExit(0, 5);
    const run = await runGit(this.#ctx, b, o);
    return run.ok ? ok(undefined) : err(lockedAsIo(run.error));
  }

  #checkWrite(key: string, scope: ConfigScope): Result<never> | undefined {
    if (!scopes.has(scope)) {
      return engineErr('InvalidArgument', 'config.scope', 'Unknown configuration scope.');
    }
    const bad = validConfigKey(key);
    if (bad !== undefined) return bad;
    if (credentialKey.test(key)) {
      return engineErr(
        'InvalidArgument',
        'config.credential',
        'Credential settings are not written through the configuration port.',
      );
    }
    return undefined;
  }

  async #list(
    repo: RepositoryInfo | null,
    scope: '--system' | '--global' | undefined,
    o: CallOptions | undefined,
  ): AsyncResult<readonly ConfigEntry[]> {
    let b = readCommand(this.#ctx, repo).sub('config');
    if (scope !== undefined) b = b.flag(scope).expectExit(0, 128);
    b = b.flag('--list').flag('-z').flag('--show-scope').flag('--show-origin');
    const run = await runGit(this.#ctx, b, o);
    if (!run.ok) return run;
    if (run.value.exitCode !== 0) {
      if (run.value.stderr.includes(unreadableFile)) return ok([]);
      return err(
        AppError.create({
          code: 'GitFailed',
          message: { key: 'error.readEngine.config.list', fallback: 'git config failed.' },
          details: {
            exitCode: run.value.exitCode,
            // The error model keeps at most 4 KB of stderr (architecture.md §10).
            stderrTail: run.value.stderr.slice(-stderrTailChars),
          },
        }),
      );
    }
    const parsed = new ConfigListParser().parseAll(run.value.stdout);
    if (!parsed.ok) return parsed;
    return ok(parsed.value.filter((e) => e.scope !== 'command'));
  }
}

/** A locked config file is an I/O condition for this port, not a locked index. */
function lockedAsIo(e: AppError): AppError {
  if (e.code !== 'IndexLocked') return e;
  return AppError.create({
    code: 'Io',
    message: {
      key: 'error.readEngine.config.locked',
      fallback: 'The configuration file is locked by another process.',
    },
    retryable: true,
    details: e.details,
    cause: e,
  });
}
