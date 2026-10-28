//! `git fetch --progress` with prune, tags, refspecs and depth (F-073, F-082; port of
//! `remote/fetch.ts`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_git_exec::is_allowed_config_key;
use gitaverse_git_write::internal::{text, without_signal};
use gitaverse_kernel::{CallOptions, MessageParam, Result};
use gitaverse_ports::{
    FetchOptions, FetchRemotes, FetchResult, NetworkOperation, NetworkOptions, Platform, RefChange,
    RefChangeKind,
};

use crate::context::{PoolDisposalPolicy, RemoteContext};
use crate::locks::LockScope;
use crate::network::{NetworkSpec, run_network};
use crate::operation::{OperationControl, start_operation};
use crate::remotes::list as list_remotes;
use crate::validate::{check_positive_int, check_refspec, check_remote_name, invalid};

/// Refs owned by the core (undo journal); never reported.
const INTERNAL_PREFIX: &str = "refs/gitaverse/";

/// A ref name → object id snapshot.
pub(crate) type RefSnapshot = BTreeMap<String, Oid>;

/// The `for-each-ref` format of a snapshot: object id, ref name and, for a symbolic ref, its
/// target.
const SNAPSHOT_FORMAT: &str = "%(objectname) %(refname) %(symref)";

/// Parses `for-each-ref --format=%(objectname) %(refname) %(symref)` output (internal refs,
/// symbolic refs and junk lines skipped; a line without the third field is a direct ref).
///
/// Symbolic refs (`refs/remotes/origin/HEAD`) are left out: they are aliases whose value moves
/// with their target, which the snapshot already holds. Counting them would report the same
/// move twice, and moving the alias back on undo would move its target (git dereferences it).
pub(crate) fn parse_ref_snapshot(bytes: &[u8]) -> RefSnapshot {
    let mut out = RefSnapshot::new();
    for line in text(bytes).split('\n') {
        let Some((oid, rest)) = line.split_once(' ') else {
            continue;
        };
        let (name, symref) = rest.split_once(' ').unwrap_or((rest, ""));
        if oid.is_empty()
            || name.is_empty()
            || !symref.is_empty()
            || name.starts_with(INTERNAL_PREFIX)
        {
            continue;
        }
        if let Ok(oid) = Oid::parse(oid) {
            out.insert(name.to_owned(), oid);
        }
    }
    out
}

/// The refs that differ between two snapshots, sorted by name.
pub(crate) fn diff_snapshots(before: &RefSnapshot, after: &RefSnapshot) -> Vec<RefChange> {
    let mut changes = Vec::new();
    for (name, to) in after {
        match before.get(name) {
            None => changes.push(RefChange {
                ref_name: name.clone(),
                kind: RefChangeKind::Created,
                from: None,
                to: Some(to.clone()),
            }),
            Some(from) if from != to => changes.push(RefChange {
                ref_name: name.clone(),
                kind: RefChangeKind::Updated,
                from: Some(from.clone()),
                to: Some(to.clone()),
            }),
            Some(_) => {}
        }
    }
    for (name, from) in before {
        if !after.contains_key(name) {
            changes.push(RefChange {
                ref_name: name.clone(),
                kind: RefChangeKind::Deleted,
                from: Some(from.clone()),
                to: None,
            });
        }
    }
    changes.sort_by(|a, b| a.ref_name.cmp(&b.ref_name));
    changes
}

/// Every direct ref of `repo` (internal and symbolic refs excluded).
pub(crate) async fn snapshot_refs(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<RefSnapshot> {
    let out = ctx
        .run(
            &ctx.git(Some(repo))
                .sub("for-each-ref")
                .opt("--format", SNAPSHOT_FORMAT)
                .read_only(),
            opts,
            &[],
        )
        .await?;
    Ok(parse_ref_snapshot(&out.stdout))
}

/// Locks a fetch may leave behind: ref locks, `packed-refs.lock`, `shallow.lock`,
/// `config.lock`.
pub(crate) fn fetch_lock_scope(ctx: &RemoteContext, repo: &RepositoryInfo) -> LockScope {
    let p = ctx.path;
    let common = repo.common_dir.as_str();
    LockScope {
        files: vec![
            p.join(&[common, "packed-refs.lock"]),
            p.join(&[common, "shallow.lock"]),
            p.join(&[common, "config.lock"]),
        ],
        dirs: vec![p.join(&[common, "refs"])],
    }
}

struct ValidFetch {
    /// The named remotes (empty for `--all`).
    remotes: Vec<String>,
    args: Vec<String>,
    flags: Vec<&'static str>,
    depth: Option<u64>,
}

fn validate(opts: &FetchOptions) -> Result<ValidFetch> {
    let none: &[(&str, MessageParam)] = &[];
    let mut flags = Vec::new();
    if opts.prune || opts.prune_tags {
        flags.push("--prune");
    }
    if opts.prune_tags {
        flags.push("--prune-tags");
    }
    match opts.tags {
        Some(true) => flags.push("--tags"),
        Some(false) => flags.push("--no-tags"),
        None => {}
    }
    if opts.unshallow {
        if opts.depth.is_some() {
            return Err(invalid(
                "error.remote.depthUnshallow",
                "depth and unshallow cannot be combined.",
                none,
                Vec::new(),
            ));
        }
        flags.push("--unshallow");
    }
    let depth = opts
        .depth
        .map(|d| check_positive_int(u64::from(d), "depth"))
        .transpose()?;
    let mut args = Vec::new();
    let mut remotes = Vec::new();
    match &opts.remotes {
        FetchRemotes::All => {
            if !opts.refspecs.is_empty() {
                return Err(invalid(
                    "error.remote.refspecsAll",
                    "Refspecs need exactly one remote.",
                    none,
                    Vec::new(),
                ));
            }
            flags.push("--all");
        }
        FetchRemotes::Names(names) => {
            if names.is_empty() {
                return Err(invalid(
                    "error.remote.noRemotes",
                    "Name at least one remote to fetch.",
                    none,
                    Vec::new(),
                ));
            }
            for r in names {
                args.push(check_remote_name(r)?.to_owned());
            }
            remotes.clone_from(&args);
            if args.iter().collect::<BTreeSet<_>>().len() != args.len() {
                return Err(invalid(
                    "error.remote.duplicateRemote",
                    "A remote is named twice.",
                    none,
                    Vec::new(),
                ));
            }
            if args.len() > 1 {
                if !opts.refspecs.is_empty() {
                    return Err(invalid(
                        "error.remote.refspecsMultiple",
                        "Refspecs need exactly one remote.",
                        none,
                        Vec::new(),
                    ));
                }
                flags.push("--multiple");
            }
            for s in &opts.refspecs {
                args.push(check_refspec(s)?.to_owned());
            }
        }
    }
    Ok(ValidFetch {
        remotes,
        args,
        flags,
        depth,
    })
}

/// Whether the read engine's `cat-file` pools are closed before this fetch.
fn dispose_pools(ctx: &RemoteContext) -> bool {
    match ctx.deps.pool_disposal {
        PoolDisposalPolicy::Always => true,
        PoolDisposalPolicy::Win32 => ctx.platform() == Platform::Win32,
        PoolDisposalPolicy::Never => false,
    }
}

async fn run_fetch(
    ctx: Arc<RemoteContext>,
    repo: RepositoryInfo,
    fetch: FetchOptions,
    network: NetworkOptions,
    opts: CallOptions,
    control: OperationControl,
) -> Result<FetchResult> {
    let valid = validate(&fetch)?;
    let signalled = CallOptions {
        cancel: control.token().clone(),
        ..opts.clone()
    };
    if dispose_pools(&ctx)
        && let Err(e) = ctx.deps.pools.dispose_for(&repo).await
    {
        tracing::warn!(code = e.code().as_str(), "remote.fetch.poolsDisposeFailed");
    }
    let fetched_remotes = match &fetch.remotes {
        FetchRemotes::Names(_) => valid.remotes.clone(),
        FetchRemotes::All => match list_remotes(&ctx, &repo, &signalled).await {
            Ok(all) => all.into_iter().map(|r| r.name).collect(),
            Err(e) => {
                tracing::warn!(code = e.code().as_str(), "remote.fetch.remotesUnreadable");
                Vec::new()
            }
        },
    };
    let before = snapshot_refs(&ctx, &repo, &signalled).await?;
    let mut b = ctx.git(Some(&repo)).sub("fetch").progress();
    // git 2.48+ creates `refs/remotes/<name>/HEAD` when it is missing (and moves it with
    // `followRemoteHEAD=always`); older git and the TypeScript original never touch it. Pinning
    // `never` keeps a fetch's ref changes the same on every git version, so its undo restores
    // exactly the refs it reports. `remote set-head` still sets it on demand.
    for name in &fetched_remotes {
        let key = format!("remote.{name}.followRemoteHEAD");
        if is_allowed_config_key(&key) {
            b = b.config(&key, "never");
        }
    }
    for f in &valid.flags {
        b = b.flag(f);
    }
    if let Some(depth) = valid.depth {
        b = b.opt("--depth", &depth.to_string());
    }
    for a in &valid.args {
        b = b.arg(a);
    }
    run_network(
        &ctx,
        NetworkSpec {
            builder: b,
            network: &network,
            opts: &opts,
            control: Some(&control),
            lock_scope: Some(fetch_lock_scope(&ctx, &repo)),
        },
    )
    .await?;
    // The fetch is done; the refs read below must not be cancelled by a late cancellation.
    match snapshot_refs(&ctx, &repo, &without_signal(&opts)).await {
        Ok(after) => Ok(FetchResult {
            updates: diff_snapshots(&before, &after),
        }),
        Err(e) => {
            tracing::warn!(code = e.code().as_str(), "remote.fetch.snapshotFailed");
            Ok(FetchResult {
                updates: Vec::new(),
            })
        }
    }
}

/// Starts `git fetch` (see `RemotePort::fetch`).
pub(crate) fn fetch(
    ctx: &Arc<RemoteContext>,
    repo: &RepositoryInfo,
    fetch: &FetchOptions,
    network: &NetworkOptions,
    opts: &CallOptions,
) -> NetworkOperation<FetchResult> {
    let (ctx, repo, fetch, network, call) = (
        Arc::clone(ctx),
        repo.clone(),
        fetch.clone(),
        network.clone(),
        opts.clone(),
    );
    let spawn = ctx.deps.spawn.clone();
    start_operation(
        move |control| run_fetch(ctx, repo, fetch, network, call, control),
        &opts.cancel,
        spawn.as_ref(),
    )
}
