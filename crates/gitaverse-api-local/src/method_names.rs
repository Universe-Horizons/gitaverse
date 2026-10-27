//! The dedicated method of each command kind (port of `method-names.ts`). Every kind can also
//! run through `commands.run`.

/// The dedicated method that runs each command kind (TS `commandKindMethods`), in the order of
/// `COMMAND_KINDS`. A test checks it is exhaustive over the kinds and that every method is
/// served by the group.
pub const COMMAND_KIND_METHODS: &[(&str, &str)] = &[
    ("stage", "staging.stage"),
    ("unstage", "staging.unstage"),
    ("stageHunks", "staging.stageHunks"),
    ("unstageHunks", "staging.unstageHunks"),
    ("applyPatch", "staging.applyPatch"),
    ("discard", "staging.discard"),
    ("clean", "staging.clean"),
    ("revertHunkFromCommit", "staging.revertHunk"),
    ("restoreFromCommit", "staging.restore"),
    ("commit", "commit.create"),
    ("commit.amendMessage", "commit.amendMessage"),
    ("branch.create", "branch.create"),
    ("branch.delete", "branch.delete"),
    ("branch.rename", "branch.rename"),
    ("branch.checkout", "branch.checkout"),
    ("branch.setUpstream", "branch.setUpstream"),
    ("tag.create", "tag.create"),
    ("tag.delete", "tag.delete"),
    ("tag.rename", "tag.rename"),
    ("tag.move", "tag.move"),
    ("stash.push", "stash.push"),
    ("stash.apply", "stash.apply"),
    ("stash.pop", "stash.pop"),
    ("stash.drop", "stash.drop"),
    ("stash.applyPaths", "stash.applyPaths"),
    ("stash.rename", "stash.rename"),
    ("reset", "history.reset"),
    ("revert", "history.revert"),
    ("worktree.add", "worktree.add"),
    ("worktree.remove", "worktree.remove"),
    ("worktree.lock", "worktree.lock"),
    ("worktree.unlock", "worktree.unlock"),
    ("worktree.prune", "worktree.prune"),
    ("submodule.add", "submodule.add"),
    ("submodule.init", "submodule.init"),
    ("submodule.update", "submodule.update"),
    ("submodule.remove", "submodule.remove"),
    ("ignore.add", "ignore.add"),
    ("ignore.stopTracking", "ignore.stopTracking"),
    ("hooks.setHooksPath", "hooks.setPath"),
    ("hooks.setEnabled", "hooks.setEnabled"),
    ("signing.configure", "signing.configure"),
];

/// The dedicated method of `kind`, if it has one.
pub fn command_kind_method(kind: &str) -> Option<&'static str> {
    COMMAND_KIND_METHODS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, m)| *m)
}
