/**
 * `GitCommandBuilder`: immutable, validated construction of git argv and environment
 * (architecture.md §11, coding-standards §7).
 */
import {
  parseRefName,
  parseRevspec,
  type RefName,
  type RepositoryInfo,
  type Revspec,
} from '@git-averse/domain';
import { err, ok, type AppError, type Result, type Secret } from '@git-averse/kernel';
import type { Pathspec, PathspecMagic, Platform } from '@git-averse/ports';

import type { GitInstallation } from '../locate/installation.js';

import {
  isAllowedConfigKey,
  isAllowedConfigValue,
  pinnedConfig,
  type AllowedConfigKey,
} from './config-keys.js';
import {
  filterInheritedEnv,
  isValidEnvName,
  pinnedEnv,
  pinnedEnvFor,
  readOnlyEnv,
  traceEnv,
} from './env.js';
import {
  containsSecret,
  invalidCommand,
  redactArg,
  type CancelMode,
  type GitCommand,
  type NonSecret,
} from './git-command.js';
import {
  forbiddenOptionsFor,
  isGitSubcommand,
  optionNameOf,
  subcommandTokens,
  supportsEndOfOptions,
  supportsPathspecFromFile,
  supportsProgress,
  type GitSubcommand,
} from './subcommands.js';

/** Default execution deadline of a command (ms from spawn); `progress()` commands have none. */
export const defaultGitTimeoutMs = 120_000;

/**
 * Above this many UTF-16 code units of pathspecs, commands that support it read their
 * pathspecs from stdin (`--pathspec-from-file=- --pathspec-file-nul`): Windows limits a command
 * line to 32 767 characters.
 */
export const pathspecArgvBudget = 24_000;

/** Options the builder manages itself; passing them through `flag`/`opt` is refused. */
const managedOptions: ReadonlySet<string> = new Set([
  '--',
  '--end-of-options',
  '--literal-pathspecs',
  '--glob-pathspecs',
  '--noglob-pathspecs',
  '--icase-pathspecs',
  '--pathspec-from-file',
  '--pathspec-file-nul',
  '--progress',
  '--no-pager',
  '--paginate',
]);

/** Options that make git run a program or redirect the repository; never allowed. */
const dangerousOptions: ReadonlySet<string> = new Set([
  '--upload-pack',
  '--receive-pack',
  '--exec',
  '--config',
  '--config-env',
  '--template',
  '--git-dir',
  '--work-tree',
  '--namespace',
  '--exec-path',
  '--super-prefix',
]);

const pathspecMagics: ReadonlySet<string> = new Set<PathspecMagic>([
  'literal',
  'glob',
  'exclude',
  'top',
  'icase',
]);

// Control characters other than TAB; never valid in an option or a -c value.
// eslint-disable-next-line no-control-regex
const controlChars = /[\u0000-\u0008\u000a-\u001f\u007f]/;

interface State {
  readonly repo: RepositoryInfo | null;
  readonly inst: GitInstallation;
  readonly sub?: GitSubcommand;
  readonly options: readonly string[];
  /** The option names in `options` (checked against the subcommand's forbidden set at build). */
  readonly optionNames: readonly string[];
  readonly positionals: readonly string[];
  readonly configs: readonly (readonly [string, string])[];
  readonly pathspecs?: readonly Pathspec[];
  readonly stdin?: Uint8Array;
  readonly extraEnv: Readonly<Record<string, string>>;
  readonly cwd?: string;
  readonly timeoutMs?: number;
  readonly expectedExit: readonly number[];
  readonly readOnly: boolean;
  readonly progress: boolean;
  readonly cancellable?: CancelMode;
  readonly interactiveStdin: boolean;
  readonly problem?: AppError;
}

const utf8 = new TextEncoder();
const cancelModes: ReadonlySet<string> = new Set<CancelMode>([
  'kill',
  'cooperative',
  'queued-only',
]);

/** Environment variable names are case-insensitive on Windows. */
function envKeyOf(name: string, platform: Platform): string {
  return platform === 'win32' ? name.toUpperCase() : name;
}

/** Validation shared by `flag` and the name of `opt`. */
function checkOption(f: string, what: 'flag' | 'option'): AppError | undefined {
  if (typeof f !== 'string' || f.length < 2 || !f.startsWith('-') || f === '--') {
    return invalidCommand('optionSyntax', 'A git {what} must start with "-": "{value}".', {
      what,
      value: typeof f === 'string' ? redactArg(f) : '',
    });
  }
  if (controlChars.test(f)) {
    return invalidCommand('optionControl', 'A git {what} contains a control character.', { what });
  }
  const name = optionNameOf(f);
  if (managedOptions.has(name)) {
    return invalidCommand('optionManaged', 'The option {name} is managed by the command builder.', {
      name,
    });
  }
  if (dangerousOptions.has(name)) {
    return invalidCommand('optionDangerous', 'The option {name} is not allowed.', { name });
  }
  if (containsSecret(f)) {
    return invalidCommand('secretInArgv', 'A credential must never be passed in git arguments.');
  }
  return undefined;
}

function checkValue(value: string, what: string): AppError | undefined {
  if (typeof value !== 'string') {
    return invalidCommand('valueType', 'The {what} must be a string.', { what });
  }
  if (value.includes('\0')) {
    return invalidCommand('nul', 'The {what} contains a NUL character.', { what });
  }
  if (containsSecret(value)) {
    return invalidCommand('secretInArgv', 'A credential must never be passed in git arguments.');
  }
  return undefined;
}

function renderPathspec(p: Pathspec, literalMode: boolean): string {
  if (literalMode) return p.path;
  return `:(${p.magic ?? 'literal'})${p.path}`;
}

/**
 * Immutable builder of a {@link GitCommand}. Every method returns a new builder; the receiver is
 * never modified, so a partially configured builder can be shared and extended.
 *
 * Invariants of every built command:
 * - argv starts with `--no-pager -c core.quotepath=false -c color.ui=never
 *   -c i18n.logOutputEncoding=UTF-8`, then `--literal-pathspecs` unless a pathspec asks for
 *   magic, then the allowlisted `-c` overrides, then the subcommand and its options;
 * - revisions, refs and positional arguments follow `--end-of-options` (where the subcommand
 *   understands it) and never start with `-` otherwise; pathspecs always follow `--`;
 * - a `Secret` (or any registered secret / URL credential) never appears in argv or env;
 * - env = allowlisted inherited variables ∪ explicit extras ∪ `GIT_TERMINAL_PROMPT=0`,
 *   `LC_ALL=C`, `GIT_FLUSH=1` (+ `GIT_OPTIONAL_LOCKS=0` for `readOnly()`).
 *
 * Invalid input does not throw: the first problem is kept and `build()` returns a command whose
 * `rejected` error the executor reports without spawning (`tryBuild()` returns it directly).
 */
export class GitCommandBuilder {
  readonly #s: State;

  private constructor(state: State) {
    this.#s = state;
  }

  /** Starts a command for `repo` (`null`: outside any repository) run by `inst`. */
  static for(repo: RepositoryInfo | null, inst: GitInstallation): GitCommandBuilder {
    return new GitCommandBuilder({
      repo,
      inst,
      options: [],
      optionNames: [],
      positionals: [],
      configs: [],
      extraEnv: {},
      expectedExit: [0],
      readOnly: false,
      progress: false,
      interactiveStdin: false,
    });
  }

  #with(patch: Partial<State>): this {
    // Subclasses are not supported (the constructor is private), so a new GitCommandBuilder is
    // exactly `this` type.
    return new GitCommandBuilder({ ...this.#s, ...patch }) as this;
  }

  #fail(problem: AppError): this {
    if (this.#s.problem !== undefined) return this.#with({});
    return this.#with({ problem });
  }

  /** The subcommand (once). Rejected at run time when not in the allowlist. */
  sub(name: GitSubcommand): this {
    if (this.#s.sub !== undefined) {
      return this.#fail(invalidCommand('subcommandTwice', 'The git subcommand is already set.'));
    }
    if (typeof name !== 'string' || !isGitSubcommand(name)) {
      return this.#fail(
        invalidCommand('subcommand', 'The git subcommand "{name}" is not allowed.', {
          name: String(name),
        }),
      );
    }
    return this.#with({ sub: name });
  }

  /** A subcommand option without a separate value (`-z`, `--porcelain=v2`). */
  flag<F extends `-${string}`>(f: F & NonSecret<F>): this {
    const problem = checkOption(f, 'flag');
    if (problem !== undefined) return this.#fail(problem);
    return this.#with({
      options: [...this.#s.options, f],
      optionNames: [...this.#s.optionNames, optionNameOf(f)],
    });
  }

  /**
   * An option with a value: `--name=value` for long options, `-n value` for short ones. The
   * value may start with `-` (it is bound to the option).
   */
  opt<V extends string>(name: `-${string}`, value: V & NonSecret<V>): this {
    const problem =
      checkOption(name, 'option') ??
      (name.includes('=')
        ? invalidCommand('optionName', 'An option name must not contain "=".')
        : undefined) ??
      checkValue(value, 'option value');
    if (problem !== undefined) return this.#fail(problem);
    const rendered = name.startsWith('--') ? [`${name}=${value}`] : [name, value];
    return this.#with({
      options: [...this.#s.options, ...rendered],
      optionNames: [...this.#s.optionNames, name],
    });
  }

  /** A `-c key=value` override; `key` must be in the allowlist. */
  config(key: AllowedConfigKey, value: string): this {
    if (typeof key !== 'string' || !isAllowedConfigKey(key)) {
      return this.#fail(
        invalidCommand('configKey', 'The git configuration key "{key}" is not allowed.', {
          key: String(key),
        }),
      );
    }
    const problem =
      checkValue(value, 'configuration value') ??
      (controlChars.test(value)
        ? invalidCommand('configControl', 'A configuration value contains a control character.')
        : undefined) ??
      (isAllowedConfigValue(key, value)
        ? undefined
        : invalidCommand('configValue', 'The value of {key} is not allowed.', { key }));
    if (problem !== undefined) return this.#fail(problem);
    return this.#with({ configs: [...this.#s.configs, [key, value]] });
  }

  /** A revision (placed after `--end-of-options`); re-validated at run time. */
  rev(r: Revspec): this {
    const parsed = typeof r === 'string' ? parseRevspec(r) : parseRevspec('');
    if (!parsed.ok) return this.#fail(parsed.error);
    const problem = checkValue(r, 'revision');
    if (problem !== undefined) return this.#fail(problem);
    return this.#with({ positionals: [...this.#s.positionals, r] });
  }

  /** A full reference name (placed after `--end-of-options`); re-validated at run time. */
  ref(r: RefName): this {
    const parsed = typeof r === 'string' ? parseRefName(r) : parseRefName('');
    if (!parsed.ok) return this.#fail(parsed.error);
    const problem = checkValue(r, 'reference');
    if (problem !== undefined) return this.#fail(problem);
    return this.#with({ positionals: [...this.#s.positionals, r] });
  }

  /**
   * Additive: a positional argument that is neither a revision nor a pathspec (a config key, a
   * worktree path, a stash message...). Placed after `--end-of-options`; a value starting with
   * `-` is refused for subcommands that do not understand that marker.
   */
  arg<V extends string>(value: V & NonSecret<V>): this {
    const problem =
      checkValue(value, 'argument') ??
      (value === '' ? invalidCommand('argEmpty', 'A git argument is empty.') : undefined);
    if (problem !== undefined) return this.#fail(problem);
    return this.#with({ positionals: [...this.#s.positionals, value] });
  }

  /**
   * Pathspecs, always after `--`. Literal unless one of them asks for magic (then every
   * pathspec carries explicit magic, `:(literal)` by default). Calling it with an empty list
   * still emits `--` (to disambiguate revisions from paths). Repeated calls append.
   */
  pathspecs(p: readonly Pathspec[]): this {
    for (const spec of p) {
      if (typeof spec.path !== 'string' || spec.path === '') {
        return this.#fail(invalidCommand('pathspecEmpty', 'A pathspec is empty.'));
      }
      if (spec.path.includes('\0')) {
        return this.#fail(
          invalidCommand('nul', 'The {what} contains a NUL character.', { what: 'pathspec' }),
        );
      }
      if (containsSecret(spec.path)) {
        return this.#fail(
          invalidCommand('secretInArgv', 'A credential must never be passed in git arguments.'),
        );
      }
      if (spec.magic !== undefined && !pathspecMagics.has(spec.magic)) {
        return this.#fail(invalidCommand('pathspecMagic', 'Unknown pathspec magic.'));
      }
    }
    return this.#with({ pathspecs: [...(this.#s.pathspecs ?? []), ...p] });
  }

  /** Bytes for stdin (a string or `Secret` is UTF-8 encoded). Secrets travel only this way. */
  stdin(data: Uint8Array | string | Secret): this {
    const bytes = typeof data === 'string' ? utf8.encode(data) : data.slice();
    return this.#with({ stdin: bytes });
  }

  /**
   * Extra environment variables (explicit, so they bypass the inherited allowlist — e.g.
   * `GIT_INDEX_FILE` for the undo backup). Pinned hardening variables cannot be overridden.
   */
  env(extra: Readonly<Record<string, string>>): this {
    const next: Record<string, string> = { ...this.#s.extraEnv };
    const platform = this.#s.inst.platform;
    const pinnedKeys = new Set(
      [...Object.keys(pinnedEnv), ...Object.keys(readOnlyEnv), ...Object.keys(traceEnv)].map((k) =>
        envKeyOf(k, platform),
      ),
    );
    for (const [k, v] of Object.entries(extra)) {
      if (!isValidEnvName(k)) {
        return this.#fail(invalidCommand('envName', 'Invalid environment variable name.'));
      }
      if (pinnedKeys.has(envKeyOf(k, platform))) {
        return this.#fail(
          invalidCommand('envPinned', 'The environment variable {name} is set by the builder.', {
            name: k,
          }),
        );
      }
      if (typeof v !== 'string' || v.includes('\0')) {
        return this.#fail(invalidCommand('envValue', 'Invalid value for {name}.', { name: k }));
      }
      if (containsSecret(v)) {
        return this.#fail(
          invalidCommand(
            'secretInEnv',
            'A credential must never be passed in the git environment.',
            {
              name: k,
            },
          ),
        );
      }
      next[k] = v;
    }
    return this.#with({ extraEnv: next });
  }

  /** Working directory (default: the worktree, or the git directory of a bare repository). */
  cwd(p: string): this {
    if (typeof p !== 'string' || p === '' || p.includes('\0')) {
      return this.#fail(invalidCommand('cwd', 'Invalid working directory.'));
    }
    return this.#with({ cwd: p });
  }

  /** Execution deadline in ms from spawn (`Infinity` for none). */
  timeout(ms: number): this {
    if (typeof ms !== 'number' || Number.isNaN(ms) || ms <= 0) {
      return this.#fail(invalidCommand('timeout', 'A timeout must be a positive number of ms.'));
    }
    return this.#with({ timeoutMs: ms });
  }

  /** Exit codes that count as success (replaces the default `[0]`). */
  expectExit(...codes: number[]): this {
    if (codes.length === 0 || codes.some((c) => !Number.isInteger(c) || c < 0 || c > 255)) {
      return this.#fail(invalidCommand('expectExit', 'Expected exit codes must be 0..255.'));
    }
    return this.#with({ expectedExit: [...new Set(codes)] });
  }

  /** The command only reads: `GIT_OPTIONAL_LOCKS=0`, cancellation kills it. */
  readOnly(): this {
    return this.#with({ readOnly: true });
  }

  /** Requests `--progress` output on stderr and lifts the default timeout. */
  progress(): this {
    return this.#with({ progress: true });
  }

  /** Additive: overrides the cancellation class (default `kill` for reads, `queued-only` else). */
  cancellable(mode: CancelMode): this {
    if (!cancelModes.has(mode)) {
      return this.#fail(invalidCommand('cancellable', 'Unknown cancellation mode.'));
    }
    return this.#with({ cancellable: mode });
  }

  /** Additive: keeps stdin open for `GitExecutor.stream(...).stdin` (long-lived processes). */
  interactiveStdin(): this {
    return this.#with({ interactiveStdin: true });
  }

  /** Builds the command, or the first validation problem. */
  tryBuild(): Result<GitCommand> {
    const cmd = this.build();
    return cmd.rejected === undefined ? ok(cmd) : err(cmd.rejected);
  }

  /**
   * Builds the immutable command. Never throws: an invalid builder yields a command carrying
   * `rejected`, which `GitExecutor` returns as `Err(InvalidArgument)` without spawning.
   */
  build(): GitCommand {
    const s = this.#s;
    const sub = s.sub;
    let problem = s.problem;
    if (problem === undefined && sub === undefined) {
      problem = invalidCommand('subcommandMissing', 'A git command needs a subcommand.');
    }
    const subcommand: GitSubcommand = sub ?? 'version';
    const eoo = supportsEndOfOptions(subcommand);
    if (problem === undefined && !eoo && s.positionals.some((p) => p.startsWith('-'))) {
      problem = invalidCommand('argDash', 'An argument of "{sub}" must not start with "-".', {
        sub: subcommand,
      });
    }
    const forbidden = forbiddenOptionsFor(subcommand);
    const forbiddenName = s.optionNames.find((n) => forbidden.has(n));
    if (problem === undefined && forbiddenName !== undefined) {
      problem = invalidCommand('optionDangerous', 'The option {name} is not allowed.', {
        name: forbiddenName,
      });
    }
    if (problem === undefined && s.progress && !supportsProgress(subcommand)) {
      problem = invalidCommand('progress', '"{sub}" does not report progress.', {
        sub: subcommand,
      });
    }
    if (problem === undefined && s.interactiveStdin && s.stdin !== undefined) {
      problem = invalidCommand(
        'stdinTwice',
        'Interactive stdin cannot be combined with stdin bytes.',
      );
    }

    const specs = s.pathspecs ?? [];
    const literalMode = specs.every((p) => p.magic === undefined || p.magic === 'literal');
    const rendered = specs.map((p) => renderPathspec(p, literalMode));
    const head: string[] = ['--no-pager'];
    for (const [k, v] of pinnedConfig) head.push('-c', `${k}=${v}`);
    if (literalMode) head.push('--literal-pathspecs');
    for (const [k, v] of s.configs) head.push('-c', `${k}=${v}`);

    const options = [...s.options];
    if (s.progress) options.push('--progress');
    let stdin = s.stdin;
    let tail: string[] = [];
    const specLength = rendered.reduce((n, p) => n + p.length + 1, 0);
    if (
      specLength > pathspecArgvBudget &&
      supportsPathspecFromFile(subcommand) &&
      stdin === undefined &&
      !s.interactiveStdin
    ) {
      options.push('--pathspec-from-file=-', '--pathspec-file-nul');
      stdin = utf8.encode(rendered.join('\0'));
    } else if (s.pathspecs !== undefined) {
      tail = ['--', ...rendered];
    }
    const positionals =
      s.positionals.length > 0 && eoo ? ['--end-of-options', ...s.positionals] : [...s.positionals];
    const args = Object.freeze([
      ...head,
      ...subcommandTokens(subcommand),
      ...options,
      ...positionals,
      ...tail,
    ]);

    const env: Record<string, string> = {};
    // An extra replaces an inherited variable of the same (on Windows: case-insensitive) name,
    // so the child never sees two spellings of one variable.
    const overridden = new Set(Object.keys(s.extraEnv).map((k) => envKeyOf(k, s.inst.platform)));
    const policy = s.inst.envPolicy ?? {};
    for (const [k, v] of Object.entries(filterInheritedEnv(s.inst.env, s.inst.platform, policy))) {
      if (!overridden.has(envKeyOf(k, s.inst.platform))) env[k] = v;
    }
    Object.assign(env, s.extraEnv, pinnedEnvFor(s.readOnly, policy));
    const cwd = s.cwd ?? s.repo?.worktree ?? s.repo?.gitDir ?? undefined;
    const cmd: GitCommand = {
      executable: s.inst.executable,
      args,
      ...(cwd === undefined ? {} : { cwd }),
      env: Object.freeze(env),
      ...(stdin === undefined ? {} : { stdin }),
      timeoutMs: s.timeoutMs ?? (s.progress ? Number.POSITIVE_INFINITY : defaultGitTimeoutMs),
      expectedExit: Object.freeze([...s.expectedExit]),
      readOnly: s.readOnly,
      redactedArgv: Object.freeze(['git', ...args].map(redactArg)),
      subcommand,
      ...(s.repo === null ? {} : { repoId: s.repo.id }),
      cancellable: s.cancellable ?? (s.readOnly ? 'kill' : 'queued-only'),
      interactiveStdin: s.interactiveStdin,
      progress: s.progress,
      extraEnvKeys: Object.freeze(Object.keys(s.extraEnv)),
      gitVersion: s.inst.version.raw,
      ...(policy.inheritTrace === true ? { inheritTrace: true } : {}),
      ...(problem === undefined ? {} : { rejected: problem }),
    };
    return Object.freeze(cmd);
  }
}
