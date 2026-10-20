import { mkdir, mkdtemp, realpath, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

import { DateSequence } from './dates.js';
import { keepTemporaryFiles, removeWithRetry } from './fs-utils.js';
import { runGit, text } from './git-runner.js';

/** The isolated environment every fixture runs git in. */
export interface IsolatedGitEnv {
  /** Complete environment for child processes; contains no inherited `GIT_*` variable. */
  readonly env: Readonly<Record<string, string>>;
  /** Temporary HOME directory (holds the pinned global config). */
  readonly home: string;
  /** The git executable used. */
  readonly git: string;
  /** Next value of the monotonic date counter (ISO 8601 with a fixed `+0000` offset). */
  nextDate(): string;
  /** Removes every temporary directory of this environment, retrying on EBUSY. */
  dispose(): Promise<void>;
}

export interface IsolatedGitEnvOptions {
  /** Git executable. Default: `GIT_AVERSE_TEST_GIT`, then `git` from PATH. */
  readonly git?: string;
  /** Pinned `core.autocrlf`. Default false. */
  readonly autocrlf?: boolean;
  /** Extra global config, `section.name` or `section.subsection.name` to value. */
  readonly extraConfig?: Readonly<Record<string, string>>;
}

/** Every variable `assembleEnv` always sets. Documented here so tests can assert on it. */
export const PINNED_ENV_KEYS = [
  'HOME',
  'USERPROFILE',
  'XDG_CONFIG_HOME',
  'GIT_CONFIG_GLOBAL',
  'GIT_CONFIG_NOSYSTEM',
  'GIT_TERMINAL_PROMPT',
  'GIT_EDITOR',
  'GIT_SEQUENCE_EDITOR',
  'GIT_MERGE_AUTOEDIT',
  'GIT_PAGER',
  'PAGER',
  'GIT_ASKPASS',
  'GIT_ATTR_NOSYSTEM',
  'LC_ALL',
  'LANG',
  'LANGUAGE',
  'TZ',
] as const;

/** Variables copied from the parent process: the minimum needed to locate and run programs. */
const passThrough = [
  'PATH',
  'Path',
  'PATHEXT',
  'SystemRoot',
  'SYSTEMROOT',
  'windir',
  'ComSpec',
  'TEMP',
  'TMP',
  'TMPDIR',
] as const;

export interface AssembleEnvInput {
  readonly home: string;
  readonly configPath: string;
  readonly parent: Readonly<Record<string, string | undefined>>;
}

/** Pure assembly of the child environment: pinned keys plus a whitelist of parent variables. */
export function assembleEnv(input: AssembleEnvInput): Record<string, string> {
  const env: Record<string, string> = {};
  for (const key of passThrough) {
    const v = input.parent[key];
    if (v !== undefined) env[key] = v;
  }
  env['HOME'] = input.home;
  env['USERPROFILE'] = input.home;
  env['XDG_CONFIG_HOME'] = join(input.home, '.config');
  env['GIT_CONFIG_GLOBAL'] = input.configPath;
  env['GIT_CONFIG_NOSYSTEM'] = '1';
  env['GIT_TERMINAL_PROMPT'] = '0';
  env['GIT_EDITOR'] = 'true';
  env['GIT_SEQUENCE_EDITOR'] = 'true';
  env['GIT_MERGE_AUTOEDIT'] = 'no';
  env['GIT_PAGER'] = 'cat';
  env['PAGER'] = 'cat';
  env['GIT_ASKPASS'] = 'true';
  env['GIT_ATTR_NOSYSTEM'] = '1';
  env['LC_ALL'] = 'C';
  env['LANG'] = 'C';
  env['LANGUAGE'] = 'C';
  env['TZ'] = 'UTC';
  return env;
}

/** Content of the pinned global git config. */
export function renderGlobalConfig(o: { readonly autocrlf: boolean }): string {
  return [
    '[user]',
    '\tname = Fixture User',
    '\temail = fixture@example.com',
    '[init]',
    '\tdefaultBranch = main',
    '[core]',
    `\tautocrlf = ${o.autocrlf ? 'true' : 'false'}`,
    '\tsafecrlf = false',
    '\tfsmonitor = false',
    '\tuntrackedCache = false',
    '\tlongpaths = true',
    '\teditor = true',
    '\tpager = cat',
    '[commit]',
    '\tgpgsign = false',
    '[tag]',
    '\tgpgsign = false',
    '\tforceSignAnnotated = false',
    '[gc]',
    '\tauto = 0',
    '[maintenance]',
    '\tauto = false',
    '[advice]',
    '\tdetachedHead = false',
    '\tstatusHints = false',
    '\tcommitBeforeMerge = false',
    '[color]',
    '\tui = false',
    '[merge]',
    '\tconflictStyle = merge',
    '[pull]',
    '\trebase = false',
    '[rerere]',
    '\tenabled = false',
    '[protocol "file"]',
    '\tallow = always',
    '[safe]',
    '\tdirectory = *',
    '',
  ].join('\n');
}

/**
 * Creates a temporary HOME with a pinned global git config and returns the environment to run git
 * in. The user's `~/.gitconfig`, `$XDG_CONFIG_HOME/git/config`, the system config and every
 * inherited `GIT_*` variable are ignored.
 */
export async function makeIsolatedGitEnv(
  opts: IsolatedGitEnvOptions = {},
): Promise<IsolatedGitEnv> {
  const git = opts.git ?? process.env['GIT_AVERSE_TEST_GIT'] ?? 'git';
  // realpath: on macOS `tmpdir()` is a symlink and git reports resolved paths.
  const root = await realpath(await mkdtemp(join(tmpdir(), 'git-averse-fx-')));
  const home = join(root, 'home');
  const configPath = join(home, '.gitconfig');
  const env = assembleEnv({ home, configPath, parent: process.env });
  try {
    await mkdir(home, { recursive: true });
    await writeFile(configPath, renderGlobalConfig({ autocrlf: opts.autocrlf ?? false }));
    for (const [key, value] of Object.entries(opts.extraConfig ?? {})) {
      if (key.startsWith('-')) throw new Error(`invalid extraConfig ${key}: must not start with -`);
      const r = await runGit(git, ['config', '--file', configPath, key, value], { env });
      if (r.code !== 0) throw new Error(`invalid extraConfig ${key}: ${r.stderr.trim()}`);
    }
    const version = await runGit(git, ['--version'], { env });
    if (version.code !== 0) throw new Error(`cannot run git (${git}): ${text(version)}`);
  } catch (e) {
    // Nothing of a failed environment is left behind.
    await removeWithRetry(root);
    throw e;
  }
  const dates = new DateSequence();
  let disposed = false;
  return {
    env,
    home,
    git,
    nextDate: () => dates.next(),
    async dispose() {
      if (disposed) return;
      disposed = true;
      if (!keepTemporaryFiles()) await removeWithRetry(root);
    },
  };
}

/** Directory that holds `home` and every repository created in `env` (internal). */
export function envRoot(env: IsolatedGitEnv): string {
  // `home` is always `<root>/home`.
  return dirname(env.home);
}
