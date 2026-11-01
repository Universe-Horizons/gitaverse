//! The literal allowlist of git subcommands the core may run (coding-standards §7), plus the
//! per-subcommand facts the builder needs: whether `--end-of-options` is understood and whether
//! `--progress` is accepted. Port of `command/subcommands.ts`.

/// Every single-word subcommand the builder accepts. Multi-word entries (`stash push`) select an
/// action of a command family and are split into separate argv tokens.
///
/// Deliberately absent: commands that execute arbitrary programs or serve repositories
/// (`daemon`, `upload-pack`, `receive-pack`, `filter-branch`, `instaweb`, `web--browse`,
/// `difftool`, `mergetool`, `credential*`, `bisect run`, `submodule foreach`, `help`).
pub const GIT_SUBCOMMANDS: [&str; 77] = [
    "add",
    "apply",
    "archive",
    "blame",
    "branch",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-ref-format",
    "checkout",
    "cherry-pick",
    "clean",
    "clone",
    "commit",
    "commit-graph",
    "commit-tree",
    "config",
    "count-objects",
    "describe",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "fetch",
    "for-each-ref",
    "format-patch",
    "fsck",
    "gc",
    "hash-object",
    "init",
    "interpret-trailers",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "maintenance",
    "merge",
    "merge-base",
    "merge-tree",
    "mktag",
    "mktree",
    "mv",
    "name-rev",
    "notes",
    "pack-refs",
    "prune",
    "pull",
    "push",
    "read-tree",
    "rebase",
    "reflog",
    "remote",
    "repack",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "shortlog",
    "show",
    "show-ref",
    "sparse-checkout",
    "stash",
    "status",
    "submodule",
    "switch",
    "symbolic-ref",
    "tag",
    "update-index",
    "update-ref",
    "var",
    "verify-commit",
    "verify-tag",
    "version",
    "worktree",
    "write-tree",
];

/// Actions of the command families (`<family> <action>`). `submodule foreach` runs an arbitrary
/// command and is deliberately absent.
const FAMILY_ACTIONS: &[(&str, &[&str])] = &[
    (
        "stash",
        &[
            "push", "list", "show", "apply", "pop", "drop", "store", "create", "branch", "clear",
        ],
    ),
    (
        "worktree",
        &[
            "add", "list", "lock", "unlock", "move", "remove", "prune", "repair",
        ],
    ),
    (
        "submodule",
        &[
            "add",
            "status",
            "init",
            "deinit",
            "update",
            "sync",
            "set-branch",
            "set-url",
            "absorbgitdirs",
        ],
    ),
    ("commit-graph", &["write", "verify"]),
    ("maintenance", &["run"]),
    ("notes", &["list", "show", "add", "remove"]),
    (
        "remote",
        &[
            "add", "remove", "rename", "set-url", "get-url", "show", "prune",
        ],
    ),
    (
        "sparse-checkout",
        &["list", "init", "set", "add", "disable", "reapply"],
    ),
];

/// True for a known root, or a known family followed by one of its actions (exactly one space).
pub fn is_git_subcommand(name: &str) -> bool {
    let mut parts = name.split(' ');
    let (Some(first), second, None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    match second {
        None => GIT_SUBCOMMANDS.contains(&first),
        Some(action) => FAMILY_ACTIONS
            .iter()
            .any(|(family, actions)| *family == first && actions.contains(&action)),
    }
}

/// The argv tokens of a subcommand (`stash push` → `["stash", "push"]`).
pub(crate) fn subcommand_tokens(name: &str) -> Vec<&str> {
    name.split(' ').collect()
}

/// The root of a subcommand (`stash push` → `stash`).
pub(crate) fn subcommand_root(name: &str) -> &str {
    name.split(' ').next().unwrap_or(name)
}

/// Subcommands whose option parser rejects or misreads `--end-of-options` (verified against git
/// 2.43): `checkout`/`reset` treat it as a path or refuse it after other options, `restore` and
/// `stash push` take only pathspecs, `blame`, `check-attr`, `check-ref-format`, `var` and the
/// `submodule` family have their own usage parsers, and `archive`/`update-index` stop treating a
/// later `--` as the pathspec separator; `stash store` refuses it since git 2.4x ("requires one
/// <commit> argument", seen with 2.56). For these the builder omits the marker and instead
/// refuses positional values that start with `-`.
const NO_END_OF_OPTIONS: &[&str] = &[
    "archive",
    "blame",
    "check-attr",
    "check-ref-format",
    "checkout",
    "reset",
    "restore",
    "stash push",
    "stash store",
    "stash",
    "update-index",
    "var",
];

/// Command families (every action) that reject `--end-of-options`.
const NO_END_OF_OPTIONS_ROOTS: &[&str] = &["submodule"];

/// True when `--end-of-options` may be placed before the positional arguments of `name`.
pub(crate) fn supports_end_of_options(name: &str) -> bool {
    !NO_END_OF_OPTIONS.contains(&name) && !NO_END_OF_OPTIONS_ROOTS.contains(&subcommand_root(name))
}

/// Subcommands that refuse pathspec magic (`fatal: pathspec magic not supported by this
/// command: 'literal'`, git 2.43): `check-ignore` matches paths against ignore rules, so the
/// builder leaves out `--literal-pathspecs` for it and passes its paths without magic (Rust
/// addition; the analysis sends its paths on stdin).
const NO_LITERAL_PATHSPECS: &[&str] = &["check-ignore"];

/// True when the global `--literal-pathspecs` may be passed with `name`.
pub(crate) fn supports_literal_pathspecs(name: &str) -> bool {
    !NO_LITERAL_PATHSPECS.contains(&name)
}

/// Per-subcommand short aliases of the globally refused options (`--config`, `--upload-pack`,
/// `--exec`): the same letters are harmless elsewhere (`switch -c`, `add -u`), so they are
/// refused only where they make git run a program or write configuration into a fresh clone.
const FORBIDDEN_OPTIONS: &[(&str, &[&str])] = &[("clone", &["-c", "-u"]), ("rebase", &["-x"])];

/// Option names (without `=value`) that `name` must never receive.
pub(crate) fn forbidden_options_for(name: &str) -> &'static [&'static str] {
    let lookup = |key: &str| {
        FORBIDDEN_OPTIONS
            .iter()
            .find(|(sub, _)| *sub == key)
            .map(|(_, list)| *list)
    };
    lookup(name)
        .or_else(|| lookup(subcommand_root(name)))
        .unwrap_or(&[])
}

/// The name part of an option token (`--format=%H` → `--format`).
pub(crate) fn option_name_of(token: &str) -> &str {
    token.split_once('=').map_or(token, |(name, _)| name)
}

/// Subcommands that accept `--progress` (output on stderr while not attached to a terminal).
const PROGRESS_CAPABLE: &[&str] = &[
    "checkout",
    "clone",
    "commit-graph write",
    "fetch",
    "gc",
    "pull",
    "push",
    "repack",
    "submodule update",
    "switch",
    "maintenance run",
    "worktree add",
];

/// True when `name` accepts `--progress`.
pub(crate) fn supports_progress(name: &str) -> bool {
    PROGRESS_CAPABLE.contains(&name)
}

/// Subcommands that read pathspecs from stdin with `--pathspec-from-file=- --pathspec-file-nul`
/// (used when the pathspec list would exceed the command-line length limit).
const PATHSPEC_FROM_FILE_CAPABLE: &[&str] = &[
    "add",
    "checkout",
    "commit",
    "reset",
    "restore",
    "rm",
    "stash push",
];

/// True when `name` supports `--pathspec-from-file`.
pub(crate) fn supports_pathspec_from_file(name: &str) -> bool {
    PATHSPEC_FROM_FILE_CAPABLE.contains(&name)
}

#[cfg(test)]
pub(crate) const FAMILIES: &[(&str, &[&str])] = FAMILY_ACTIONS;
