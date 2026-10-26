//! `git clone --progress` (F-072; port of `remote/clone.ts`): full, shallow (depth / since),
//! partial (blobless, treeless, blob size limit), sparse (cone) and bare clones, combined as a
//! list of strategies.
//!
//! A clone is all-or-nothing: when git fails, is killed, or a follow-up step (sparse checkout)
//! fails, the destination is removed again (or emptied, when it was an existing empty
//! directory), so a later attempt starts clean.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gitaverse_domain::RepoPath;
use gitaverse_git_exec::GitCommandBuilder;
use gitaverse_git_write::internal::{engine_error, stderr_of};
use gitaverse_kernel::{CallOptions, DetailValue, ErrorCode, MessageParam, Result};
use gitaverse_ports::{
    CloneFilter, CloneKind, CloneOptions, CloneResult, FileKind, NetworkOperation, NetworkOptions,
    RemoveOptions,
};
use regex::Regex;

use crate::context::{RemoteContext, dirname};
use crate::network::{NetworkSpec, run_network};
use crate::operation::{OperationControl, start_operation};
use crate::validate::{
    check_branch_name, check_positive_int, check_remote_name, check_sparse_paths, check_url,
    invalid, matches, pattern,
};

const NONE: &[(&str, MessageParam)] = &[];

/// One clone kind (Strategy pattern): validation, argv contribution and a follow-up step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloneStrategy {
    /// `--bare`.
    Bare,
    /// `--depth`, `--shallow-since`.
    Shallow,
    /// `--filter`.
    Partial,
    /// `--sparse`, then `sparse-checkout set --cone` in the new repository.
    Sparse,
}

/// The strategies in argv order. `Full` is implied when no shallow, partial or sparse applies.
pub(crate) const CLONE_STRATEGIES: [CloneStrategy; 4] = [
    CloneStrategy::Bare,
    CloneStrategy::Shallow,
    CloneStrategy::Partial,
    CloneStrategy::Sparse,
];

fn filter_spec(filter: CloneFilter) -> String {
    match filter {
        CloneFilter::BlobNone => "blob:none".to_owned(),
        CloneFilter::TreeZero => "tree:0".to_owned(),
        CloneFilter::BlobLimit { blob_limit_bytes } => format!("blob:limit={blob_limit_bytes}"),
    }
}

impl CloneStrategy {
    pub(crate) fn kind(self) -> CloneKind {
        match self {
            Self::Bare => CloneKind::Bare,
            Self::Shallow => CloneKind::Shallow,
            Self::Partial => CloneKind::Partial,
            Self::Sparse => CloneKind::Sparse,
        }
    }

    pub(crate) fn applies(self, opts: &CloneOptions) -> bool {
        match self {
            Self::Bare => opts.bare,
            Self::Shallow => opts.depth.is_some() || opts.since.is_some(),
            Self::Partial => opts.filter.is_some(),
            Self::Sparse => opts.sparse_paths.is_some(),
        }
    }

    fn validate(self, opts: &CloneOptions, sparse_cone: bool) -> Result<()> {
        match self {
            Self::Bare => {
                if opts.sparse_paths.is_some() || opts.no_checkout || opts.recurse_submodules {
                    return Err(invalid(
                        "error.remote.bareCombination",
                        "A bare clone has no checkout, sparse paths or submodules.",
                        NONE,
                        Vec::new(),
                    ));
                }
            }
            Self::Shallow => {
                if let Some(depth) = opts.depth {
                    check_positive_int(u64::from(depth), "depth")?;
                }
                if opts.since.is_some_and(|s| s < 0) {
                    return Err(invalid(
                        "error.remote.since",
                        "The shallow-since time must be Unix seconds.",
                        NONE,
                        Vec::new(),
                    ));
                }
            }
            Self::Partial => {
                if let Some(CloneFilter::BlobLimit { blob_limit_bytes }) = opts.filter {
                    check_positive_int(blob_limit_bytes, "blob size limit")?;
                }
            }
            Self::Sparse => {
                if !sparse_cone {
                    return Err(engine_error(
                        ErrorCode::Unsupported,
                        "error.remote.sparseCone",
                        "This git does not support cone sparse checkout.",
                        Vec::new(),
                        NONE,
                    ));
                }
                if opts.no_checkout {
                    return Err(invalid(
                        "error.remote.sparseNoCheckout",
                        "Sparse paths need a checkout.",
                        NONE,
                        Vec::new(),
                    ));
                }
                check_sparse_paths(opts.sparse_paths.as_deref().unwrap_or_default())?;
            }
        }
        Ok(())
    }

    fn configure(self, b: GitCommandBuilder, opts: &CloneOptions) -> GitCommandBuilder {
        match self {
            Self::Bare => b.flag("--bare"),
            Self::Shallow => {
                let mut out = b;
                if let Some(depth) = opts.depth {
                    out = out.opt("--depth", &depth.to_string());
                }
                if let Some(since) = opts.since {
                    out = out.opt("--shallow-since", &shallow_since_date(since));
                }
                if opts.recurse_submodules {
                    out = out.flag("--shallow-submodules");
                }
                out
            }
            Self::Partial => match opts.filter {
                Some(filter) => b.opt("--filter", &filter_spec(filter)),
                None => b,
            },
            Self::Sparse => b.flag("--sparse"),
        }
    }

    /// Runs in the new repository after git clone succeeded.
    async fn after(
        self,
        ctx: &RemoteContext,
        dest: &str,
        opts: &CloneOptions,
        call: &CallOptions,
    ) -> Result<()> {
        if self != Self::Sparse {
            return Ok(());
        }
        let paths = check_sparse_paths(opts.sparse_paths.as_deref().unwrap_or_default())?;
        let b = ctx
            .git(None)
            .cwd(dest)
            .sub("sparse-checkout set")
            .flag("--cone")
            .flag("--stdin")
            .stdin(format!("{}\n", paths.join("\n")));
        ctx.exec(&b, call, &[]).await
    }
}

/// Days since 1970-01-01 → (year, month, day) in the proleptic Gregorian calendar.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `--shallow-since` value for Unix seconds (`YYYY-MM-DD HH:MM:SS +0000`, git's date parser).
pub(crate) fn shallow_since_date(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let secs = seconds.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} +0000",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// The kinds a clone with `opts` combines.
pub(crate) fn clone_kinds(opts: &CloneOptions) -> Vec<CloneKind> {
    let kinds: Vec<CloneKind> = CLONE_STRATEGIES
        .iter()
        .filter(|s| s.applies(opts))
        .map(|s| s.kind())
        .collect();
    if kinds.iter().any(|k| *k != CloneKind::Bare) {
        kinds
    } else {
        std::iter::once(CloneKind::Full).chain(kinds).collect()
    }
}

static URL_SCHEME: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^[A-Za-z][A-Za-z0-9+.-]*://"));
static DRIVE: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"^[A-Za-z]:[\\/]"));

/// A local path (not a URL or scp-like address): git then ignores depth and filters.
pub(crate) fn is_local_path(url: &str) -> bool {
    if matches(&URL_SCHEME, url) {
        return false;
    }
    if matches(&DRIVE, url) {
        return true;
    }
    if url.starts_with(['.', '/', '\\', '~']) {
        return true;
    }
    // scp-like `host:path` (a colon before the first slash).
    let colon = url.find(':');
    let slash = url.find(['/', '\\']);
    !matches!((colon, slash), (Some(c), s) if c > 0 && s.is_none_or(|s| c < s))
}

/// The destination of a clone, as checked before git runs.
#[derive(Debug, Clone)]
struct Destination {
    path: RepoPath,
    /// Existing ancestor used as the working directory of `git clone`.
    cwd: String,
    /// The destination existed as an empty directory (cleanup empties it instead of removing).
    existed: bool,
}

async fn check_destination(
    ctx: &RemoteContext,
    dest: &Path,
    opts: &CallOptions,
) -> Result<Destination> {
    let refuse = || {
        invalid(
            "error.remote.destination",
            "The clone destination must be an absolute path.",
            NONE,
            Vec::new(),
        )
    };
    let text = dest.to_str().ok_or_else(refuse)?;
    let path = RepoPath::parse(text).map_err(|_| refuse())?;
    if !ctx.path.is_absolute(text) || text.contains(['\r', '\n']) {
        return Err(refuse());
    }
    let fs = ctx.fs();
    let mut existed = false;
    if let Some(st) = fs.stat(dest, opts).await? {
        if st.kind != FileKind::Directory {
            return Err(engine_error(
                ErrorCode::PreconditionFailed,
                "error.remote.destinationExists",
                "The destination exists.",
                vec![("reason", DetailValue::from("alreadyExists"))],
                NONE,
            ));
        }
        if !fs.read_dir(dest, opts).await?.is_empty() {
            return Err(engine_error(
                ErrorCode::PreconditionFailed,
                "error.remote.destinationNotEmpty",
                "The destination is not an empty directory.",
                vec![("reason", DetailValue::from("alreadyExists"))],
                NONE,
            ));
        }
        existed = true;
    }
    let mut cwd = dirname(ctx.path, text);
    loop {
        if fs.exists(Path::new(&cwd), opts).await {
            break;
        }
        let up = dirname(ctx.path, &cwd);
        if up == cwd {
            break;
        }
        cwd = up;
    }
    Ok(Destination { path, cwd, existed })
}

/// git refused the destination: it appeared (or was filled) after `check_destination`.
static DESTINATION_TAKEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(r"(?m)^fatal: destination path '.*' already exists and is not an empty directory")
});

/// Removes what a failed clone left: the destination, or its contents when it pre-existed.
async fn rollback(ctx: &RemoteContext, d: &Destination) {
    let fs = ctx.fs();
    let opts = CallOptions::default();
    let recursive = RemoveOptions { recursive: true };
    let dest = Path::new(d.path.as_str());
    if !d.existed {
        if let Err(e) = fs.remove(dest, &recursive, &opts).await {
            tracing::warn!(code = e.code().as_str(), "remote.clone.cleanupFailed");
        }
        return;
    }
    let Ok(entries) = fs.read_dir(dest, &opts).await else {
        return;
    };
    for e in entries {
        let child = ctx.path.join(&[d.path.as_str(), &e.name.to_string_lossy()]);
        if let Err(e) = fs.remove(Path::new(&child), &recursive, &opts).await {
            tracing::warn!(code = e.code().as_str(), "remote.clone.cleanupFailed");
        }
    }
}

async fn run_clone(
    ctx: Arc<RemoteContext>,
    url: String,
    dest: PathBuf,
    clone: CloneOptions,
    network: NetworkOptions,
    opts: CallOptions,
    control: OperationControl,
) -> Result<CloneResult> {
    let u = check_url(&url)?;
    let sparse_cone = ctx.deps.installation.capabilities.sparse_cone;
    let active: Vec<CloneStrategy> = CLONE_STRATEGIES
        .into_iter()
        .filter(|s| s.applies(&clone))
        .collect();
    for s in &active {
        s.validate(&clone, sparse_cone)?;
    }
    let mut b = ctx.git(None).sub("clone").progress();
    if let Some(origin) = &clone.origin {
        b = b.opt("--origin", check_remote_name(origin)?);
    }
    if let Some(branch) = &clone.branch {
        b = b.opt("--branch", check_branch_name(branch)?);
    }
    if clone.single_branch {
        b = b.flag("--single-branch");
    }
    if clone.no_tags {
        b = b.flag("--no-tags");
    }
    if clone.no_checkout {
        b = b.flag("--no-checkout");
    }
    if clone.recurse_submodules {
        b = b.flag("--recurse-submodules");
    }
    for s in &active {
        b = s.configure(b, &clone);
    }
    let needs_transport = active
        .iter()
        .any(|s| matches!(s, CloneStrategy::Shallow | CloneStrategy::Partial));
    if needs_transport && is_local_path(u) {
        b = b.flag("--no-local");
    }
    if clone.lfs_skip_smudge {
        b = b.env(&[("GIT_LFS_SKIP_SMUDGE", "1")]);
    }
    let signalled = CallOptions {
        cancel: control.token().clone(),
        ..opts.clone()
    };
    let d = check_destination(&ctx, &dest, &signalled).await?;
    b = b.cwd(d.cwd.as_str()).arg(u).arg(d.path.as_str());

    if let Err(e) = run_network(
        &ctx,
        NetworkSpec {
            builder: b,
            network: &network,
            opts: &opts,
            control: Some(&control),
            lock_scope: None,
        },
    )
    .await
    {
        // Something else filled the destination between our check and git's own: it is not
        // ours to remove.
        if !matches(&DESTINATION_TAKEN, stderr_of(&e)) {
            rollback(&ctx, &d).await;
        }
        return Err(e);
    }
    for s in &active {
        if let Err(e) = s.after(&ctx, d.path.as_str(), &clone, &signalled).await {
            rollback(&ctx, &d).await;
            return Err(e);
        }
    }
    Ok(CloneResult {
        path: d.path,
        kinds: clone_kinds(&clone),
    })
}

/// Starts `git clone` (see `RemotePort::clone_repository`).
pub(crate) fn clone(
    ctx: &Arc<RemoteContext>,
    url: &str,
    dest: &Path,
    clone: &CloneOptions,
    network: &NetworkOptions,
    opts: &CallOptions,
) -> NetworkOperation<CloneResult> {
    let (ctx, url, dest, clone, network, call) = (
        Arc::clone(ctx),
        url.to_owned(),
        dest.to_path_buf(),
        clone.clone(),
        network.clone(),
        opts.clone(),
    );
    let spawn = ctx.deps.spawn.clone();
    start_operation(
        move |control| run_clone(ctx, url, dest, clone, network, call, control),
        &opts.cancel,
        spawn.as_ref(),
    )
}

#[cfg(test)]
pub(crate) fn patterns_compile() -> bool {
    URL_SCHEME.is_some() && DRIVE.is_some() && DESTINATION_TAKEN.is_some()
}
