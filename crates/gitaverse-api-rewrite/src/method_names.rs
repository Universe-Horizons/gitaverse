//! The method that runs each rewrite command kind (TS `method-names.ts`).

/// The dedicated method that runs each rewrite command kind the group exposes, or `None` for
/// the kinds another group owns (Gitflow belongs to the productivity group), in the order of
/// `REWRITE_COMMAND_KINDS` (TS `rewriteCommandKindMethods`; TS checked exhaustiveness at
/// compile time, a test checks it here).
///
/// `rewrite.continue` / `rewrite.skip` / `rewrite.abort` are reachable through the
/// `operation.*` methods; `merge.fastForward` and `merge.squash` have their own.
pub const REWRITE_COMMAND_KIND_METHODS: [(&str, Option<&str>); 14] = [
    ("merge", Some("merge.run")),
    ("merge.fastForward", Some("merge.fastForward")),
    ("merge.squash", Some("merge.squash")),
    ("rebase", Some("rebase.run")),
    ("cherryPick", Some("cherryPick.run")),
    ("rewrite.continue", Some("operation.continue")),
    ("rewrite.skip", Some("operation.skip")),
    ("rewrite.abort", Some("operation.abort")),
    ("conflict.takeSide", Some("conflicts.takeSide")),
    ("conflict.resolve", Some("conflicts.resolve")),
    ("conflict.markResolved", Some("conflicts.markResolved")),
    ("gitflow.init", None),
    ("gitflow.start", None),
    ("gitflow.finish", None),
];

/// The method of the command kind `kind`: `Some(None)` for a kind another group owns, `None`
/// for a kind that is not a rewrite command kind.
pub fn rewrite_command_kind_method(kind: &str) -> Option<Option<&'static str>> {
    REWRITE_COMMAND_KIND_METHODS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, m)| *m)
}
