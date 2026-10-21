/**
 * Allowlist of `-c <key>=<value>` overrides (architecture.md §11). Keys that make git run
 * programs (`core.pager`, `core.editor`, `core.sshCommand`, `diff.external`, `*.textconv`,
 * `filter.*`, `gpg.program`, `credential.helper`, `core.hooksPath`, ...) are deliberately absent.
 */

/** Every key `GitCommandBuilder.config()` accepts (case as documented by git). */
export const allowedConfigKeys = [
  'advice.detachedHead',
  'advice.statusHints',
  'advice.commitBeforeMerge',
  'advice.resolveConflict',
  'advice.skippedCherryPicks',
  'commit.gpgSign',
  'commitGraph.readChangedPaths',
  'commitGraph.changedPathsVersion',
  'core.abbrev',
  'core.autocrlf',
  'core.commentChar',
  'core.commitGraph',
  'core.fsmonitor',
  'core.longpaths',
  'core.precomposeUnicode',
  'core.safecrlf',
  'core.splitIndex',
  'core.untrackedCache',
  'diff.algorithm',
  'diff.ignoreSubmodules',
  'diff.mnemonicPrefix',
  'diff.noprefix',
  'diff.relative',
  'diff.renameLimit',
  'diff.renames',
  'fetch.writeCommitGraph',
  'gc.auto',
  'gc.writeCommitGraph',
  'gpg.format',
  'i18n.commitEncoding',
  'init.defaultBranch',
  'log.decorate',
  'log.mailmap',
  'log.showSignature',
  'maintenance.auto',
  'merge.conflictStyle',
  'merge.renames',
  'pack.useBitmaps',
  'protocol.file.allow',
  'pull.rebase',
  'rebase.autoStash',
  'rerere.enabled',
  'status.relativePaths',
  'status.renames',
  'status.showUntrackedFiles',
  'status.submoduleSummary',
  'submodule.recurse',
  'tag.gpgSign',
  'user.email',
  'user.name',
  'user.signingKey',
] as const;

/** A `-c` key the builder accepts. */
export type AllowedConfigKey = (typeof allowedConfigKeys)[number];

/** Overrides the builder always sets; `config()` cannot change them. */
export const pinnedConfig: readonly (readonly [string, string])[] = [
  ['core.quotepath', 'false'],
  ['color.ui', 'never'],
  ['i18n.logOutputEncoding', 'UTF-8'],
];

const lowerKeys: ReadonlySet<string> = new Set(allowedConfigKeys.map((k) => k.toLowerCase()));

/** Runtime check matching {@link AllowedConfigKey}; git config keys are case-insensitive. */
export function isAllowedConfigKey(key: string): key is AllowedConfigKey {
  return lowerKeys.has(key.toLowerCase());
}

/**
 * Keys whose value is restricted further because another value would run a program:
 * `core.fsmonitor` accepts a hook path in addition to booleans.
 */
const booleanOnly: ReadonlySet<string> = new Set(['core.fsmonitor']);

const booleans: ReadonlySet<string> = new Set([
  'true',
  'false',
  'yes',
  'no',
  'on',
  'off',
  '1',
  '0',
]);

/** True when `value` is acceptable for `key` (beyond the generic NUL/newline/secret checks). */
export function isAllowedConfigValue(key: AllowedConfigKey, value: string): boolean {
  if (booleanOnly.has(key.toLowerCase())) return booleans.has(value.toLowerCase());
  return true;
}
