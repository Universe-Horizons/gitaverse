/**
 * The literal allowlist of git subcommands the core may run (coding-standards §7), plus the
 * per-subcommand facts the builder needs: whether `--end-of-options` is understood and whether
 * `--progress` is accepted.
 */

/** Actions of `git stash`. */
type StashAction =
  'push' | 'list' | 'show' | 'apply' | 'pop' | 'drop' | 'store' | 'create' | 'branch' | 'clear';
/** Actions of `git worktree`. */
type WorktreeAction = 'add' | 'list' | 'lock' | 'unlock' | 'move' | 'remove' | 'prune' | 'repair';
/** Actions of `git submodule` (`foreach` runs an arbitrary command and is deliberately absent). */
type SubmoduleAction =
  | 'add'
  | 'status'
  | 'init'
  | 'deinit'
  | 'update'
  | 'sync'
  | 'set-branch'
  | 'set-url'
  | 'absorbgitdirs';
/** Actions of `git commit-graph`. */
type CommitGraphAction = 'write' | 'verify';
/** Actions of `git maintenance`. */
type MaintenanceAction = 'run';
/** Actions of `git notes`. */
type NotesAction = 'list' | 'show' | 'add' | 'remove';
/** Actions of `git remote`. */
type RemoteAction = 'add' | 'remove' | 'rename' | 'set-url' | 'get-url' | 'show' | 'prune';
/** Actions of `git sparse-checkout`. */
type SparseCheckoutAction = 'list' | 'init' | 'set' | 'add' | 'disable' | 'reapply';

/**
 * Every subcommand the builder accepts. Multi-word entries (`'stash push'`) select an action of
 * a command family and are split into separate argv tokens.
 *
 * Deliberately absent: commands that execute arbitrary programs or serve repositories
 * (`daemon`, `upload-pack`, `receive-pack`, `filter-branch`, `instaweb`, `web--browse`, `difftool`,
 * `mergetool`, `credential*`, `bisect run`, `submodule foreach`, `help`), and `config
 * --global/--system` writes are the caller's responsibility (only `config` itself is listed).
 */
export const gitSubcommands = [
  'add',
  'apply',
  'archive',
  'blame',
  'branch',
  'cat-file',
  'check-attr',
  'check-ignore',
  'check-ref-format',
  'checkout',
  'cherry-pick',
  'clean',
  'clone',
  'commit',
  'commit-graph',
  'commit-tree',
  'config',
  'count-objects',
  'describe',
  'diff',
  'diff-files',
  'diff-index',
  'diff-tree',
  'fetch',
  'for-each-ref',
  'format-patch',
  'fsck',
  'gc',
  'hash-object',
  'init',
  'interpret-trailers',
  'log',
  'ls-files',
  'ls-remote',
  'ls-tree',
  'maintenance',
  'merge',
  'merge-base',
  'merge-tree',
  'mktag',
  'mktree',
  'mv',
  'name-rev',
  'notes',
  'pack-refs',
  'prune',
  'pull',
  'push',
  'read-tree',
  'rebase',
  'reflog',
  'remote',
  'repack',
  'reset',
  'restore',
  'rev-list',
  'rev-parse',
  'revert',
  'rm',
  'shortlog',
  'show',
  'show-ref',
  'sparse-checkout',
  'stash',
  'status',
  'submodule',
  'switch',
  'symbolic-ref',
  'tag',
  'update-index',
  'update-ref',
  'var',
  'verify-commit',
  'verify-tag',
  'version',
  'worktree',
  'write-tree',
] as const;

/** A single-word subcommand from {@link gitSubcommands}. */
export type GitSubcommandRoot = (typeof gitSubcommands)[number];

/** A subcommand the builder accepts: a root or `<family> <action>`. */
export type GitSubcommand =
  | GitSubcommandRoot
  | `stash ${StashAction}`
  | `worktree ${WorktreeAction}`
  | `submodule ${SubmoduleAction}`
  | `commit-graph ${CommitGraphAction}`
  | `maintenance ${MaintenanceAction}`
  | `notes ${NotesAction}`
  | `remote ${RemoteAction}`
  | `sparse-checkout ${SparseCheckoutAction}`;

const familyActions: Readonly<Record<string, readonly string[]>> = {
  stash: ['push', 'list', 'show', 'apply', 'pop', 'drop', 'store', 'create', 'branch', 'clear'],
  worktree: ['add', 'list', 'lock', 'unlock', 'move', 'remove', 'prune', 'repair'],
  submodule: [
    'add',
    'status',
    'init',
    'deinit',
    'update',
    'sync',
    'set-branch',
    'set-url',
    'absorbgitdirs',
  ],
  'commit-graph': ['write', 'verify'],
  maintenance: ['run'],
  notes: ['list', 'show', 'add', 'remove'],
  remote: ['add', 'remove', 'rename', 'set-url', 'get-url', 'show', 'prune'],
  'sparse-checkout': ['list', 'init', 'set', 'add', 'disable', 'reapply'],
};

const rootSet: ReadonlySet<string> = new Set<string>(gitSubcommands);

/**
 * Runtime check matching the {@link GitSubcommand} type: a known root, or a known family
 * followed by one of its actions (exactly one space).
 */
export function isGitSubcommand(name: string): name is GitSubcommand {
  const parts = name.split(' ');
  if (parts.length === 1) return rootSet.has(name);
  if (parts.length !== 2) return false;
  const [family = '', action = ''] = parts;
  return familyActions[family]?.includes(action) === true;
}

/** The argv tokens of a validated subcommand (`'stash push'` → `['stash', 'push']`). */
export function subcommandTokens(name: GitSubcommand): readonly string[] {
  return name.split(' ');
}

/** The root of a subcommand (`'stash push'` → `'stash'`). */
export function subcommandRoot(name: GitSubcommand): GitSubcommandRoot {
  const root = name.split(' ')[0] ?? name;
  // Every GitSubcommand starts with a root from gitSubcommands (by construction of the type).
  return root as GitSubcommandRoot;
}

/**
 * Subcommands whose option parser rejects or misreads `--end-of-options` (verified against git
 * 2.43): `checkout`/`reset` treat it as a path or refuse it after other options, `restore` and
 * `stash push` take only pathspecs, `blame`, `check-attr`, `check-ref-format`, `var` and the
 * `submodule` family have their own usage parsers, and `archive`/`update-index` stop treating a
 * later `--` as the pathspec separator. For these the builder omits the marker and instead
 * refuses positional values that start with `-` (revisions and ref names never do: their brands
 * forbid it).
 */
const noEndOfOptions: ReadonlySet<string> = new Set([
  'archive',
  'blame',
  'check-attr',
  'check-ref-format',
  'checkout',
  'reset',
  'restore',
  'stash push',
  'stash',
  'update-index',
  'var',
]);

/** Command families (every action) that reject `--end-of-options`. */
const noEndOfOptionsRoots: ReadonlySet<string> = new Set(['submodule']);

/** True when `--end-of-options` may be placed before the positional arguments of `name`. */
export function supportsEndOfOptions(name: GitSubcommand): boolean {
  return !noEndOfOptions.has(name) && !noEndOfOptionsRoots.has(subcommandRoot(name));
}

/**
 * Per-subcommand short aliases of the globally refused options (`--config`, `--upload-pack`,
 * `--exec`): the same letters are harmless elsewhere (`switch -c`, `add -u`), so they are
 * refused only where they make git run a program or write configuration into a fresh clone.
 */
const forbiddenOptions: Readonly<Record<string, readonly string[]>> = {
  clone: ['-c', '-u'],
  rebase: ['-x'],
};

const noOptions: ReadonlySet<string> = new Set();

/** Option names (without `=value`) that `name` must never receive. */
export function forbiddenOptionsFor(name: GitSubcommand): ReadonlySet<string> {
  const list = forbiddenOptions[name] ?? forbiddenOptions[subcommandRoot(name)];
  return list === undefined ? noOptions : new Set(list);
}

/** The name part of an option token (`--format=%H` → `--format`). */
export function optionNameOf(token: string): string {
  const eq = token.indexOf('=');
  return eq < 0 ? token : token.slice(0, eq);
}

/** Subcommands that accept `--progress` (output on stderr while not attached to a terminal). */
const progressCapable: ReadonlySet<string> = new Set([
  'checkout',
  'clone',
  'commit-graph write',
  'fetch',
  'gc',
  'pull',
  'push',
  'repack',
  'submodule update',
  'switch',
  'maintenance run',
  'worktree add',
]);

/** True when `name` accepts `--progress`. */
export function supportsProgress(name: GitSubcommand): boolean {
  return progressCapable.has(name);
}

/**
 * Subcommands that read pathspecs from stdin with `--pathspec-from-file=- --pathspec-file-nul`
 * (used when the pathspec list would exceed the command-line length limit).
 */
const pathspecFromFileCapable: ReadonlySet<string> = new Set([
  'add',
  'checkout',
  'commit',
  'reset',
  'restore',
  'rm',
  'stash push',
]);

/** True when `name` supports `--pathspec-from-file`. */
export function supportsPathspecFromFile(name: GitSubcommand): boolean {
  return pathspecFromFileCapable.has(name);
}
