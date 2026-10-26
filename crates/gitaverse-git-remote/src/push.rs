//! `git push --progress --porcelain` with lease, upstream, tags and delete (F-076–F-078; port
//! of `remote/push.ts`).
//!
//! Per-ref outcomes come from the porcelain table on stdout. When git rejected refs, the
//! rejected rows are rendered back into git's human table (` ! [rejected] a -> b (stale info)`)
//! and handed to the shared `StderrClassifier`, so a stale lease is `StaleInfo`, a
//! non-fast-forward `NonFastForward` and a declined hook `HookRejected`, exactly as for any
//! other git command.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_git_write::internal::text;
use gitaverse_kernel::{AppError, CallOptions, DetailValue, MessageParam, Result};
use gitaverse_ports::{
    ForceWithLease, LeaseExpect, NetworkOperation, NetworkOptions, PushOptions, PushRefStatus,
    PushRefUpdate, PushRejection, PushResult,
};
use regex::Regex;

use crate::context::RemoteContext;
use crate::locks::LockScope;
use crate::network::{NetworkSpec, run_network};
use crate::operation::{OperationControl, start_operation};
use crate::validate::{check_refspec, check_remote_name, check_remote_ref, invalid, pattern};

fn flag_status(flag: char) -> Option<PushRefStatus> {
    match flag {
        ' ' => Some(PushRefStatus::FastForward),
        '+' => Some(PushRefStatus::Forced),
        '-' => Some(PushRefStatus::Deleted),
        '*' => Some(PushRefStatus::Created),
        '!' => Some(PushRefStatus::Rejected),
        '=' => Some(PushRefStatus::UpToDate),
        _ => None,
    }
}

fn rejection_of(summary: &str, reason: Option<&str>) -> PushRejection {
    if summary.starts_with("[remote ") {
        return PushRejection::RemoteRejected;
    }
    match reason {
        Some("stale info") => PushRejection::StaleInfo,
        Some("non-fast-forward") => PushRejection::NonFastForward,
        Some("fetch first") => PushRejection::FetchFirst,
        Some("already exists") => PushRejection::AlreadyExists,
        _ => PushRejection::Other,
    }
}

static TRAILING_PAREN: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"\(([^()]*)\)\s*$"));

static LEADING_BRACKET: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"^\[[^\]]*\]"));

/// Parses the porcelain table of `git push --porcelain` (`<flag>\t<from>:<to>\t<summary>`);
/// `To <url>` and `Done` lines and anything else are skipped.
pub fn parse_push_porcelain(bytes: &[u8]) -> Vec<PushRefUpdate> {
    let mut out = Vec::new();
    for raw in text(bytes).split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let mut chars = line.chars();
        let Some(status) = chars.next().and_then(flag_status) else {
            continue;
        };
        let Some(rest) = line.get(1..).and_then(|r| r.strip_prefix('\t')) else {
            continue;
        };
        let Some((refs, summary)) = rest.split_once('\t') else {
            continue;
        };
        let Some((src, dst)) = refs.split_once(':') else {
            continue;
        };
        let reason = TRAILING_PAREN
            .as_ref()
            .and_then(|r| r.captures(summary))
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_owned());
        let rejection =
            (status == PushRefStatus::Rejected).then(|| rejection_of(summary, reason.as_deref()));
        out.push(PushRefUpdate {
            src: (!src.is_empty()).then(|| src.to_owned()),
            dst: dst.to_owned(),
            status,
            summary: summary.to_owned(),
            rejection,
            reason,
        });
    }
    out
}

/// git's human table row for a rejected update (what the classifier's patterns match).
fn human_row(u: &PushRefUpdate) -> String {
    let bracket = LEADING_BRACKET
        .as_ref()
        .and_then(|r| r.find(&u.summary))
        .map_or("[rejected]", |m| m.as_str());
    let reason = u
        .reason
        .as_ref()
        .map_or_else(String::new, |r| format!(" ({r})"));
    format!(
        " ! {bracket} {} -> {}{reason}",
        u.src.as_deref().unwrap_or("(delete)"),
        u.dst
    )
}

/// Locks a push may leave locally: tracking refs and `config.lock` (`-u`).
fn push_lock_scope(ctx: &RemoteContext, repo: &RepositoryInfo) -> LockScope {
    let p = ctx.path;
    let common = repo.common_dir.as_str();
    LockScope {
        files: vec![
            p.join(&[common, "config.lock"]),
            p.join(&[common, "packed-refs.lock"]),
        ],
        dirs: vec![p.join(&[common, "refs", "remotes"])],
    }
}

/// `--force-with-lease` values; `None` is the bare flag (expect the tracking ref).
fn lease_args(lease: &ForceWithLease) -> Result<Vec<Option<String>>> {
    let none: &[(&str, MessageParam)] = &[];
    match lease {
        ForceWithLease::Off => Ok(Vec::new()),
        ForceWithLease::TrackingRefs => Ok(vec![None]),
        ForceWithLease::Leases(leases) => {
            let mut out = Vec::new();
            for l in leases {
                let r = check_remote_ref(&l.ref_name, false)?;
                out.push(Some(match &l.expect {
                    LeaseExpect::TrackingRef => r.to_owned(),
                    LeaseExpect::Absent => format!("{r}:"),
                    LeaseExpect::Oid(oid) => {
                        // An `Oid` is valid by construction; re-checked as TS does.
                        let oid = Oid::parse(oid.as_str()).map_err(|_| {
                            invalid(
                                "error.remote.leaseOid",
                                "A lease must expect an object id.",
                                none,
                                Vec::new(),
                            )
                        })?;
                        format!("{r}:{oid}")
                    }
                }));
            }
            if out.is_empty() {
                return Err(invalid(
                    "error.remote.leaseEmpty",
                    "The list of leases is empty.",
                    none,
                    Vec::new(),
                ));
            }
            Ok(out)
        }
    }
}

fn update_detail(u: &PushRefUpdate) -> DetailValue {
    let mut map = BTreeMap::new();
    let value = serde_json::to_value(u).unwrap_or_default();
    if let Some(obj) = value.as_object() {
        for (k, v) in obj {
            let d = match v {
                serde_json::Value::String(s) => DetailValue::from(s.as_str()),
                serde_json::Value::Bool(b) => DetailValue::from(*b),
                _ => DetailValue::Null,
            };
            map.insert(k.clone(), d);
        }
    }
    DetailValue::from(map)
}

/// `e` with `extra` details added (code, message, retryable flag and diagnostics kept).
fn with_details(e: AppError, extra: Vec<(&str, DetailValue)>) -> AppError {
    extra.into_iter().fold(e, |e, (k, v)| e.with_detail(k, v))
}

async fn run_push(
    ctx: Arc<RemoteContext>,
    repo: RepositoryInfo,
    push: PushOptions,
    network: NetworkOptions,
    opts: CallOptions,
    control: OperationControl,
) -> Result<PushResult> {
    let none: &[(&str, MessageParam)] = &[];
    let remote = check_remote_name(&push.remote)?;
    let leases = lease_args(&push.force_with_lease)?;
    if push.force_if_includes && leases.is_empty() {
        return Err(invalid(
            "error.remote.includesNeedsLease",
            "force-if-includes needs a lease.",
            none,
            Vec::new(),
        ));
    }
    if push.delete && (push.refspecs.is_empty() || push.tags) {
        return Err(invalid(
            "error.remote.deleteRefs",
            "Name the remote refs to delete (and no --tags).",
            none,
            Vec::new(),
        ));
    }
    let mut specs = Vec::with_capacity(push.refspecs.len());
    for s in &push.refspecs {
        let spec = if push.delete {
            check_remote_ref(s, false)?
        } else {
            check_refspec(s)?
        };
        specs.push(spec);
    }
    let mut b = ctx
        .git(Some(&repo))
        .sub("push")
        .progress()
        .flag("--porcelain")
        .expect_exit(&[0, 1]);
    for l in &leases {
        b = match l {
            None => b.flag("--force-with-lease"),
            Some(value) => b.opt("--force-with-lease", value),
        };
    }
    if push.force_if_includes {
        b = b.flag("--force-if-includes");
    }
    if push.set_upstream {
        b = b.flag("--set-upstream");
    }
    if push.tags {
        b = b.flag("--tags");
    }
    if push.follow_tags {
        b = b.flag("--follow-tags");
    }
    if push.delete {
        b = b.flag("--delete");
    }
    if push.atomic {
        b = b.flag("--atomic");
    }
    if push.no_verify {
        b = b.flag("--no-verify");
    }
    b = b.arg(remote);
    for s in &specs {
        b = b.arg(s);
    }
    let out = run_network(
        &ctx,
        NetworkSpec {
            builder: b,
            network: &network,
            opts: &opts,
            control: Some(&control),
            lock_scope: Some(push_lock_scope(&ctx, &repo)),
        },
    )
    .await?;
    let updates = parse_push_porcelain(&out.stdout);
    if out.exit_code == 0 {
        return Ok(PushResult { updates });
    }
    let rejected: Vec<&PushRefUpdate> = updates
        .iter()
        .filter(|u| u.status == PushRefStatus::Rejected)
        .collect();
    let stderr = if rejected.is_empty() {
        out.stderr.clone()
    } else {
        let rows: Vec<String> = rejected.iter().map(|u| human_row(u)).collect();
        format!("{}\n{}\n", out.stderr, rows.join("\n"))
    };
    let e = ctx.classifier.classify(
        &out.cmd,
        Some(out.exit_code),
        None,
        &stderr,
        &text(&out.stdout),
    );
    let partial = updates
        .iter()
        .any(|u| u.status != PushRefStatus::Rejected && u.status != PushRefStatus::UpToDate);
    let rejected_dst: Vec<String> = rejected.iter().map(|u| u.dst.clone()).collect();
    Err(with_details(
        e,
        vec![
            (
                "updates",
                DetailValue::from(updates.iter().map(update_detail).collect::<Vec<_>>()),
            ),
            ("rejected", DetailValue::from(rejected_dst)),
            ("partial", DetailValue::from(partial)),
        ],
    ))
}

/// Starts `git push` (see `RemotePort::push`).
pub(crate) fn push(
    ctx: &Arc<RemoteContext>,
    repo: &RepositoryInfo,
    push: &PushOptions,
    network: &NetworkOptions,
    opts: &CallOptions,
) -> NetworkOperation<PushResult> {
    let (ctx, repo, push, network, call) = (
        Arc::clone(ctx),
        repo.clone(),
        push.clone(),
        network.clone(),
        opts.clone(),
    );
    let spawn = ctx.deps.spawn.clone();
    start_operation(
        move |control| run_push(ctx, repo, push, network, call, control),
        &opts.cancel,
        spawn.as_ref(),
    )
}

/// Whether the constant patterns of this module compiled (tests).
#[cfg(test)]
pub(crate) fn patterns_compile() -> bool {
    TRAILING_PAREN.is_some() && LEADING_BRACKET.is_some()
}
