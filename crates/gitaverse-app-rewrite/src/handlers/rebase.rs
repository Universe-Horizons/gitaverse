//! Rebasing (F-087, F-088, F-095, F-100): plain and interactive rebases onto a branch or a
//! commit, of a range, down to the root, with `--rebase-merges`, autostash and
//! `--update-refs`. Port of `rewrite/handlers/rebase.ts`.

use std::sync::Arc;

use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandContext, CommandHandler, ParamIssue, RefsTouched,
    RepoSnapshot, Warning,
};
use gitaverse_app_queries::PublishedStateService;
use gitaverse_domain::{ChangeArea, HeadKind, HeadState, Oid, RefName, Revspec};
use gitaverse_kernel::{BoxFuture, ErrorCode, Message, Result};
use gitaverse_ports::{
    Pathspec, RebaseCommitItem, RebaseRange as PortRange, RebaseStartOptions, RebaseTodoItem,
};
use serde_json::Value;

use super::common::{Issues, MOVING_AREAS, RewriteHandlerDeps, before, outcome, ports_for};
use crate::internal::history::{published_warning, range_commits, roots_of};
use crate::internal::support::{
    born_head, branch_ref, is_message, is_oid, is_ref_name_param, is_rev, js_len, need_worktree,
    rev, rewrite_error, short_ref,
};
use crate::internal::undo::{Evidence, redo_outcome, undo_outcome};
use crate::plan::RebasePlan;
use crate::types::{PlanEntry, RebaseParams, RewriteOutcome, RewriteTarget};

fn label_ok(s: &str) -> bool {
    (1..=1024).contains(&js_len(s))
}

/// The issues of one plan entry (TS `planEntrySchema`) at `path`.
pub(crate) fn plan_entry_issues(e: &PlanEntry, path: &str, i: &mut Issues) {
    if let Some((_, c)) = e.as_commit() {
        i.check(is_oid(&c.oid), &format!("{path}.oid"), "an object id");
        if let Some(s) = &c.subject {
            i.check(
                js_len(s) <= 4096,
                &format!("{path}.subject"),
                "at most 4096 characters",
            );
        }
        if let Some(m) = &c.message {
            i.check(
                is_message(m),
                &format!("{path}.message"),
                "a non-empty message",
            );
        }
        return;
    }
    match e {
        PlanEntry::Exec { command } => i.check(
            (1..=8192).contains(&js_len(command)),
            &format!("{path}.command"),
            "1 to 8192 characters",
        ),
        PlanEntry::Label { label } | PlanEntry::Reset { label } => {
            i.check(
                label_ok(label),
                &format!("{path}.label"),
                "1 to 1024 characters",
            );
        }
        PlanEntry::Merge {
            heads,
            original,
            message,
        } => {
            i.check(
                (1..=64).contains(&heads.len()) && heads.iter().all(|h| label_ok(h)),
                &format!("{path}.heads"),
                "1 to 64 labels",
            );
            if let Some(o) = original {
                i.check(is_oid(o), &format!("{path}.original"), "an object id");
            }
            if let Some(m) = message {
                i.check(
                    is_message(m),
                    &format!("{path}.message"),
                    "a non-empty message",
                );
            }
        }
        PlanEntry::UpdateRef { ref_name } => i.check(
            (1..=1024).contains(&js_len(ref_name)),
            &format!("{path}.ref"),
            "1 to 1024 characters",
        ),
        PlanEntry::Break
        | PlanEntry::Pick(_)
        | PlanEntry::Reword(_)
        | PlanEntry::Edit(_)
        | PlanEntry::Squash(_)
        | PlanEntry::Fixup(_)
        | PlanEntry::Drop(_) => {}
    }
}

/// Lower-cases the object ids of a plan entry (the zod `oidSchema` transform).
pub(crate) fn lowercase_entry(e: &mut PlanEntry) {
    match e {
        PlanEntry::Pick(c)
        | PlanEntry::Reword(c)
        | PlanEntry::Edit(c)
        | PlanEntry::Squash(c)
        | PlanEntry::Fixup(c)
        | PlanEntry::Drop(c) => c.oid = c.oid.to_lowercase(),
        PlanEntry::Merge {
            original: Some(o), ..
        } => *o = o.to_lowercase(),
        PlanEntry::Merge { .. }
        | PlanEntry::Exec { .. }
        | PlanEntry::Break
        | PlanEntry::Label { .. }
        | PlanEntry::Reset { .. }
        | PlanEntry::UpdateRef { .. } => {}
    }
}

/// The port's todo items of a validated plan (TS `todoItems`).
///
/// # Errors
///
/// `InvalidArgument` for a malformed id or ref name.
pub(crate) fn todo_items(entries: &[PlanEntry]) -> Result<Vec<RebaseTodoItem>> {
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        if let Some((action, c)) = e.as_commit() {
            out.push(RebaseTodoItem::commit(
                action,
                RebaseCommitItem {
                    oid: Oid::parse(&c.oid)?,
                    subject: c.subject.clone(),
                    message: c.message.clone(),
                    fixup_message: c.fixup_message,
                },
            ));
            continue;
        }
        out.push(match e {
            PlanEntry::Merge {
                heads,
                original,
                message,
            } => RebaseTodoItem::Merge {
                heads: heads.clone(),
                original: original.as_deref().map(Oid::parse).transpose()?,
                message: message.clone(),
            },
            PlanEntry::UpdateRef { ref_name } => RebaseTodoItem::UpdateRef {
                ref_name: RefName::parse(ref_name)?,
            },
            PlanEntry::Exec { command } => RebaseTodoItem::Exec {
                command: command.clone(),
            },
            PlanEntry::Label { label } => RebaseTodoItem::Label {
                label: label.clone(),
            },
            PlanEntry::Reset { label } => RebaseTodoItem::Reset {
                label: label.clone(),
            },
            PlanEntry::Break
            | PlanEntry::Pick(_)
            | PlanEntry::Reword(_)
            | PlanEntry::Edit(_)
            | PlanEntry::Squash(_)
            | PlanEntry::Fixup(_)
            | PlanEntry::Drop(_) => RebaseTodoItem::Break,
        });
    }
    Ok(out)
}

/// The branch a rebase moves: `to`, else HEAD's branch (`None` when detached).
fn target_ref(p: &RebaseParams, head: &HeadState) -> Result<Option<RefName>> {
    if let Some(to) = &p.to {
        return branch_ref(to).map(Some);
    }
    Ok(match (head.kind, &head.ref_name) {
        (HeadKind::Branch, Some(r)) => Some(r.clone()),
        _ => None,
    })
}

/// The range the rebase replays, as a revision for the history read.
fn replayed_range(p: &RebaseParams, tip: &str) -> Result<Revspec> {
    if p.root {
        return rev(tip);
    }
    let base = p.from.as_deref().or(p.upstream.as_deref()).unwrap_or(tip);
    rev(&format!("{base}..{tip}"))
}

async fn rebase_warnings(
    ctx: &CommandContext,
    published: &PublishedStateService,
    p: &RebaseParams,
) -> Result<Vec<Warning>> {
    let tip = p.to.as_deref().unwrap_or("HEAD");
    let opts = ctx.call_options();
    let range = match range_commits(
        &*ctx.engine.log,
        ctx.info(),
        &replayed_range(p, tip)?,
        20_000,
        &opts,
    )
    .await
    {
        Ok(range) => range,
        Err(e) if matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout) => return Err(e),
        Err(e) => {
            tracing::debug!(code = e.code().as_str(), "rebase range read failed");
            return Ok(Vec::new());
        }
    };
    let oldest: Vec<Oid> = if range.truncated {
        range
            .commits
            .first()
            .map(|c| c.oid.clone())
            .into_iter()
            .collect()
    } else {
        roots_of(&range.commits)
    };
    published_warning(&ctx.session, published, &oldest, &opts).await
}

/// The `rebase` handler.
#[derive(Debug, Clone)]
pub(crate) struct RebaseHandler {
    pub(crate) deps: RewriteHandlerDeps,
    published: Arc<PublishedStateService>,
}

impl RebaseHandler {
    /// A handler over `deps` (a new `PublishedStateService` unless one is given).
    pub(crate) fn new(deps: RewriteHandlerDeps) -> Self {
        let published = deps.published.clone().unwrap_or_default();
        Self { deps, published }
    }
}

impl CommandHandler for RebaseHandler {
    type Params = RebaseParams;
    type Output = RewriteOutcome;

    fn command_type(&self) -> &'static str {
        "rebase"
    }

    fn category(&self) -> CommandCategory {
        CommandCategory::Rewrite
    }

    fn undoable(&self) -> bool {
        true
    }

    fn cancellable(&self) -> CancellationClass {
        CancellationClass::QueuedOnly
    }

    fn parse_params(&self, raw: &Value) -> std::result::Result<RebaseParams, Vec<ParamIssue>> {
        let mut p: RebaseParams = serde_json::from_value(raw.clone())
            .map_err(|e| vec![ParamIssue::new("", e.to_string())])?;
        if let Some(plan) = &mut p.plan {
            plan.iter_mut().for_each(lowercase_entry);
        }
        let issues = self.validate(&p);
        if issues.is_empty() {
            Ok(p)
        } else {
            Err(issues)
        }
    }

    fn validate(&self, p: &RebaseParams) -> Vec<ParamIssue> {
        let mut i = Issues::default();
        for (name, v) in [
            ("upstream", &p.upstream),
            ("onto", &p.onto),
            ("from", &p.from),
        ] {
            if let Some(v) = v {
                i.check(is_rev(v), name, "a revision");
            }
        }
        if let Some(to) = &p.to {
            i.check(is_ref_name_param(to, branch_ref), "to", "a valid ref name");
        }
        if let Some(plan) = &p.plan {
            i.check(
                (1..=100_000).contains(&plan.len()),
                "plan",
                "1 to 100000 entries",
            );
            for (n, e) in plan.iter().enumerate() {
                plan_entry_issues(e, &format!("plan.{n}"), &mut i);
            }
        }
        i.check(
            !(p.root && (p.upstream.is_some() || p.from.is_some() || p.to.is_some())),
            "",
            "`root` excludes `upstream`, `from` and `to`",
        );
        i.check(
            p.root || p.upstream.is_some() || p.from.is_some(),
            "",
            "one of `upstream`, `from` or `root` is required",
        );
        i.check(
            !(p.from.is_some() && p.upstream.is_none() && p.onto.is_none()),
            "",
            "`from` needs `onto` or `upstream`",
        );
        i.0
    }

    fn describe(&self, p: &RebaseParams) -> Message {
        let onto = p
            .onto
            .clone()
            .or_else(|| p.upstream.clone())
            .unwrap_or_else(|| {
                if p.root {
                    "root".to_owned()
                } else {
                    String::new()
                }
            });
        let what = p.to.as_deref().map_or("HEAD", short_ref).to_owned();
        let m = if p.plan.is_none() {
            Message::new(
                "rewrite.rebase.describe",
                format!("Rebase {what} onto {onto}"),
            )
        } else {
            Message::new(
                "rewrite.rebase.describeInteractive",
                format!("Interactive rebase of {what} onto {onto}"),
            )
        };
        m.with_param("branch", what).with_param("onto", onto)
    }

    fn touches(&self, p: &RebaseParams) -> Vec<ChangeArea> {
        let mut areas = MOVING_AREAS.to_vec();
        if p.autostash != Some(false) {
            areas.push(ChangeArea::Stash);
        }
        areas
    }

    fn refs_touched(&self, p: &RebaseParams) -> RefsTouched {
        if p.to.is_some() || p.update_refs {
            RefsTouched::All
        } else {
            RefsTouched::Head
        }
    }

    fn discards_worktree(&self, _p: &RebaseParams) -> Option<Vec<Pathspec>> {
        None
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RebaseParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            need_worktree(ctx.info())?;
            born_head(ctx).await?;
            if let Some(plan) = &p.plan {
                RebasePlan::of(plan, None).validate()?;
            }
            rebase_warnings(ctx, &self.published, p).await
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RebaseParams,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(async move {
            let ports = ports_for(ctx, &self.deps)?;
            let b = before(ctx).await?;
            let r = target_ref(p, &b.head.head)?;
            let mut target_before = b.head.oid.as_str().to_owned();
            if let Some(r) = &r
                && b.head.head.ref_name.as_ref() != Some(r)
            {
                let Some(old) = b.refs.get(r.as_str()) else {
                    return Err(rewrite_error(
                        ErrorCode::NotFound,
                        "rewrite.rebase.noBranch",
                        "The branch does not exist.",
                    )
                    .with_detail("branch", r.as_str()));
                };
                target_before = old.clone();
            }
            let interactive = p.plan.as_deref().map(todo_items).transpose()?;
            let range = if p.from.is_none() && p.to.is_none() {
                None
            } else {
                // Validation requires `upstream` when neither `from` nor `root` is given.
                let from = p
                    .from
                    .as_deref()
                    .or(p.upstream.as_deref())
                    .unwrap_or("HEAD");
                Some(PortRange {
                    from: rev(from)?,
                    to: p.to.as_deref().map(branch_ref).transpose()?,
                })
            };
            let start = RebaseStartOptions {
                upstream: p.upstream.as_deref().map(rev).transpose()?,
                onto: p.onto.as_deref().map(rev).transpose()?,
                range,
                interactive,
                rebase_merges: p.rebase_merges,
                root: p.root,
                autostash: p.autostash,
                update_refs: p.update_refs,
            };
            let out = ports
                .rebase
                .start(ctx.info(), &start, &ctx.call_options())
                .await?;
            outcome(
                ctx,
                &b,
                out.into(),
                Some(RewriteTarget {
                    ref_name: r.map(RefName::into_string),
                    before: target_before,
                }),
                None,
            )
            .await
        })
    }

    fn has_undo(&self) -> bool {
        true
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RebaseParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<()>> {
        let evidence = if p.update_refs {
            Evidence::UpdateRefsNotUndoable
        } else {
            Evidence::Rebase
        };
        Box::pin(undo_outcome(ctx, r, evidence))
    }

    fn has_redo(&self) -> bool {
        true
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        _p: &'a RebaseParams,
        _snapshot: &'a RepoSnapshot,
        r: &'a RewriteOutcome,
    ) -> BoxFuture<'a, Result<RewriteOutcome>> {
        Box::pin(async move {
            redo_outcome(ctx, r).await?;
            Ok(r.clone())
        })
    }
}
