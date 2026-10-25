//! Allowlist of `-c <key>=<value>` overrides (architecture.md §11). Port of
//! `command/config-keys.ts`.
//!
//! Keys that make git run programs (`core.pager`, `core.editor`, `core.sshCommand`,
//! `diff.external`, `*.textconv`, `filter.*`, `gpg.program`, `credential.helper`,
//! `core.hooksPath`, ...) are deliberately absent.

/// Every key [`GitCommandBuilder::config`](crate::GitCommandBuilder::config) accepts (case as
/// documented by git; matching is case-insensitive).
pub const ALLOWED_CONFIG_KEYS: [&str; 51] = [
    "advice.detachedHead",
    "advice.statusHints",
    "advice.commitBeforeMerge",
    "advice.resolveConflict",
    "advice.skippedCherryPicks",
    "commit.gpgSign",
    "commitGraph.readChangedPaths",
    "commitGraph.changedPathsVersion",
    "core.abbrev",
    "core.autocrlf",
    "core.commentChar",
    "core.commitGraph",
    "core.fsmonitor",
    "core.longpaths",
    "core.precomposeUnicode",
    "core.safecrlf",
    "core.splitIndex",
    "core.untrackedCache",
    "diff.algorithm",
    "diff.ignoreSubmodules",
    "diff.mnemonicPrefix",
    "diff.noprefix",
    "diff.relative",
    "diff.renameLimit",
    "diff.renames",
    "fetch.writeCommitGraph",
    "gc.auto",
    "gc.writeCommitGraph",
    "gpg.format",
    "i18n.commitEncoding",
    "init.defaultBranch",
    "log.decorate",
    "log.mailmap",
    "log.showSignature",
    "maintenance.auto",
    "merge.conflictStyle",
    "merge.renames",
    "pack.useBitmaps",
    "protocol.file.allow",
    "pull.rebase",
    "rebase.autoStash",
    "rerere.enabled",
    "status.relativePaths",
    "status.renames",
    "status.showUntrackedFiles",
    "status.submoduleSummary",
    "submodule.recurse",
    "tag.gpgSign",
    "user.email",
    "user.name",
    "user.signingKey",
];

/// Overrides the builder always sets; `config()` cannot change them.
pub(crate) const PINNED_CONFIG: [(&str, &str); 3] = [
    ("core.quotepath", "false"),
    ("color.ui", "never"),
    ("i18n.logOutputEncoding", "UTF-8"),
];

/// True when `key` is in [`ALLOWED_CONFIG_KEYS`]; git config keys are case-insensitive.
pub fn is_allowed_config_key(key: &str) -> bool {
    ALLOWED_CONFIG_KEYS
        .iter()
        .any(|k| k.to_lowercase() == key.to_lowercase())
}

/// Keys whose value is restricted further because another value would run a program:
/// `core.fsmonitor` accepts a hook path in addition to booleans.
const BOOLEAN_ONLY: &[&str] = &["core.fsmonitor"];

const BOOLEANS: &[&str] = &["true", "false", "yes", "no", "on", "off", "1", "0"];

/// True when `value` is acceptable for the allowlisted `key` (beyond the generic
/// NUL/newline/secret checks).
pub(crate) fn is_allowed_config_value(key: &str, value: &str) -> bool {
    if BOOLEAN_ONLY.contains(&key.to_lowercase().as_str()) {
        return BOOLEANS.contains(&value.to_lowercase().as_str());
    }
    true
}
