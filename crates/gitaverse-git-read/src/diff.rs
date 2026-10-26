//! `DiffCli`: two-phase [`DiffPort`] over `git diff` / `git diff-tree`: a `--raw -z --numstat`
//! summary, then unified patches per file (byte-capped) on demand. Port of `read/diff.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_domain::{
    Diff, DiffAlgorithm, DiffOptions, FileDiff, FileDiffSummary, FileEol, IgnoreWhitespace,
    NoNewlineAtEof, ObjectFormat, Oid, RepoRelativePath, RepositoryInfo, Revspec,
};
use gitaverse_git_exec::GitCommandBuilder;
use gitaverse_git_parsers::{DiffRawParser, UnifiedDiffParser, UnifiedDiffParserOptions};
use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result, ResultStream, StreamSummary};
use gitaverse_ports::{CommitLogPort, DiffParent, DiffPort, DiffSpec, Pathspec};

use crate::internal::{
    ReadContext, StreamPipeline, aborted_result, forward_stream, map_limit, read_command, run_git,
    settled_stream, stream_parsed,
};
use crate::read_engine_error;

/// Object id of the empty tree (the base of an unborn HEAD) in `format`.
pub fn empty_tree_oid(format: ObjectFormat) -> &'static str {
    match format {
        ObjectFormat::Sha1 => "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        ObjectFormat::Sha256 => "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
    }
}

/// Concurrency of per-commit diffs in `combined_summary` and merge (`parent: all`) diffs.
const DIFF_CONCURRENCY: usize = 4;

fn whitespace_flag(mode: IgnoreWhitespace) -> Option<&'static str> {
    match mode {
        IgnoreWhitespace::None => None,
        IgnoreWhitespace::Eol => Some("--ignore-space-at-eol"),
        IgnoreWhitespace::Change => Some("--ignore-space-change"),
        IgnoreWhitespace::All => Some("--ignore-all-space"),
    }
}

fn algorithm_name(a: DiffAlgorithm) -> &'static str {
    match a {
        DiffAlgorithm::Myers => "myers",
        DiffAlgorithm::Minimal => "minimal",
        DiffAlgorithm::Patience => "patience",
        DiffAlgorithm::Histogram => "histogram",
    }
}

/// Whether a summary or a patch is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Summary,
    Patch,
}

/// One git diff invocation: the subcommand, its form flags and its revisions.
#[derive(Debug, Clone)]
struct DiffForm {
    sub: &'static str,
    flags: &'static [&'static str],
    revs: Vec<Revspec>,
}

/// How a [`DiffSpec`] is computed: one diff, or (merge with `parent: all`) one diff per parent
/// whose files are intersected, with patches against the first parent.
#[derive(Debug, Clone)]
enum DiffPlan {
    Single(DiffForm),
    Combined(DiffForm, Vec<DiffForm>),
}

impl DiffPlan {
    fn first(&self) -> &DiffForm {
        match self {
            Self::Single(form) | Self::Combined(form, _) => form,
        }
    }
}

fn rev(s: &str) -> Result<Revspec> {
    Revspec::parse(s)
}

/// A plan of one form.
fn single(sub: &'static str, flags: &'static [&'static str], revs: Vec<Revspec>) -> DiffPlan {
    DiffPlan::Single(DiffForm { sub, flags, revs })
}

/// Diff of a commit against its first parent (the empty tree for a root commit).
fn first_parent_form(oid: &Oid) -> DiffForm {
    DiffForm {
        sub: "diff-tree",
        flags: &["-r"],
        revs: vec![Revspec::from(oid.clone())],
    }
}

/// A file of the summary whose patch git left empty (e.g. only ignored whitespace changed).
fn without_hunks(f: &FileDiffSummary) -> FileDiff {
    FileDiff {
        summary: f.clone(),
        hunks: Vec::new(),
        eol: FileEol::Lf,
        truncated: false,
        no_newline_at_eof: NoNewlineAtEof::default(),
    }
}

/// Options shared by summaries and patches (renames on by default, copies opt-in). Whitespace
/// and algorithm options shape hunks only, so summaries leave them out: with `-w` git still
/// lists a whitespace-only change in `--raw` but drops it from `--numstat`, which would unpair
/// the two sections.
fn with_options(b: &GitCommandBuilder, o: &DiffOptions, mode: Mode) -> GitCommandBuilder {
    let mut x = b
        .flag("--no-color")
        .flag("--no-ext-diff")
        .flag("--no-textconv");
    x = if o.renames == Some(false) {
        x.flag("--no-renames")
    } else {
        x.flag("--find-renames")
    };
    if o.copies == Some(true) {
        x = x.flag("--find-copies");
    }
    if let Some(limit) = o.rename_limit {
        x = x.flag(&format!("-l{limit}"));
    }
    if mode == Mode::Summary {
        return x;
    }
    if let Some(ws) = o.ignore_whitespace.and_then(whitespace_flag) {
        x = x.flag(ws);
    }
    if let Some(a) = o.algorithm {
        x = x.opt("--diff-algorithm", algorithm_name(a));
    }
    x
}

/// The shared state of the diff port (cloned into lazily opened patch streams).
struct DiffCore {
    ctx: Arc<ReadContext>,
    log: Arc<dyn CommitLogPort>,
}

/// Diffs in two phases.
///
/// Forms: `worktree` = `diff -2` (index → worktree; an unmerged path against "ours" instead of
/// a combined `--cc` patch), `index` = `diff --cached`, `head` = `diff HEAD` (the empty tree
/// when HEAD is unborn), `commit` = `diff-tree -r --root --diff-merges=first-parent <oid>`
/// (first parent), `diff-tree -r <parent> <oid>` (a given parent) or one diff per parent
/// (`All`: the files that differ from every parent, hunks against the first), `range` =
/// `diff-tree -r <from> <to>`, `stash` = `diff-tree -r refs/stash@{n}^1 refs/stash@{n}`,
/// `commit_vs_worktree` = `diff <oid>`.
///
/// Every form passes `--no-color --no-ext-diff --no-textconv`, `--find-renames` (or
/// `--no-renames`), optional `--find-copies` and `-l<n>`. Patches add whitespace and algorithm
/// flags and `-p --src-prefix=a/ --dst-prefix=b/ --submodule=short [-U<n>]`, and are cut at
/// `DiffOptions::max_bytes` per file (`FileDiff::truncated`); summary counts include whitespace
/// changes. `file` reads the summary first (so a renamed file is diffed together with its old
/// path) and returns a file without hunks when git prints no patch for it (only ignored
/// whitespace changed); `patch` with paths and rename detection does the same expansion.
/// `combined_summary(oids)` is the union of each commit's first-parent changes (first
/// occurrence wins), sorted by path.
///
/// Errors: `Unsupported` for `worktree`, `index`, `head` and `commit_vs_worktree` in a bare
/// repository.
pub(crate) struct DiffCli {
    core: Arc<DiffCore>,
}

impl DiffCli {
    pub(crate) fn new(ctx: Arc<ReadContext>, log: Arc<dyn CommitLogPort>) -> Self {
        Self {
            core: Arc::new(DiffCore { ctx, log }),
        }
    }
}

impl DiffCore {
    async fn summary(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> Result<Diff> {
        aborted_result(opts)?;
        let plan = self.plan(repo, spec, opts).await?;
        let files = self.plan_summary(repo, &plan, diff, opts).await?;
        Ok(Diff {
            files,
            truncated: false,
        })
    }

    async fn file(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        path: &RepoRelativePath,
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> Result<FileDiff> {
        aborted_result(opts)?;
        let plan = self.plan(repo, spec, opts).await?;
        let summary = self.plan_summary(repo, &plan, diff, opts).await?;
        let Some(entry) = summary.iter().find(|f| f.path == *path) else {
            return Err(not_in_diff(path));
        };
        let mut paths = vec![path.clone()];
        if let Some(orig) = &entry.orig_path {
            paths.push(orig.clone());
        }
        let mut stream = self.patch_stream(repo, plan.first(), &paths, diff, opts);
        while let Some(f) = stream.next().await {
            if f.summary.path == *path {
                return Ok(f);
            }
        }
        stream.completion().await?;
        Ok(without_hunks(entry))
    }

    async fn combined_summary(
        &self,
        repo: &RepositoryInfo,
        oids: &[Oid],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> Result<Diff> {
        aborted_result(opts)?;
        let per_commit = map_limit(oids, DIFF_CONCURRENCY, |oid, _| {
            self.summary_of(repo, first_parent_form(oid), diff, opts)
        })
        .await?;
        let mut seen: HashMap<RepoRelativePath, FileDiffSummary> = HashMap::new();
        for files in per_commit {
            for f in files {
                seen.entry(f.path.clone()).or_insert(f);
            }
        }
        let mut files: Vec<FileDiffSummary> = seen.into_values().collect();
        files.sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
        Ok(Diff {
            files,
            truncated: false,
        })
    }

    /// Resolves a spec into git invocations.
    async fn plan(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        opts: &CallOptions,
    ) -> Result<DiffPlan> {
        let needs_worktree = matches!(
            spec,
            DiffSpec::Worktree
                | DiffSpec::Index
                | DiffSpec::Head
                | DiffSpec::CommitVsWorktree { .. }
        );
        if needs_worktree && (repo.is_bare || repo.worktree.is_none()) {
            // Like StatusPort: a bare repository has no index or working tree to compare with.
            return Err(read_engine_error!(
                ErrorCode::Unsupported,
                "diff.bare",
                "A bare repository has no working tree."
            ));
        }
        Ok(match spec {
            DiffSpec::Worktree => single("diff", &["-2"], Vec::new()),
            DiffSpec::Index => single("diff", &["--cached"], Vec::new()),
            DiffSpec::Head => {
                let base = if self.head_born(repo, opts).await? {
                    rev("HEAD")?
                } else {
                    rev(empty_tree_oid(repo.object_format))?
                };
                single("diff", &[], vec![base])
            }
            DiffSpec::CommitVsWorktree { oid } => {
                single("diff", &[], vec![Revspec::from(oid.clone())])
            }
            DiffSpec::Range { from, to } => {
                single("diff-tree", &["-r"], vec![from.clone(), to.clone()])
            }
            DiffSpec::Stash { index } => {
                let entry = format!("refs/stash@{{{index}}}");
                single(
                    "diff-tree",
                    &["-r"],
                    vec![rev(&format!("{entry}^1"))?, rev(&entry)?],
                )
            }
            DiffSpec::Commit { oid, parent } => {
                self.commit_plan(
                    repo,
                    oid,
                    parent.as_ref().unwrap_or(&DiffParent::First),
                    opts,
                )
                .await?
            }
        })
    }

    async fn commit_plan(
        &self,
        repo: &RepositoryInfo,
        oid: &Oid,
        parent: &DiffParent,
        opts: &CallOptions,
    ) -> Result<DiffPlan> {
        let against = |p: &Oid| DiffForm {
            sub: "diff-tree",
            flags: &["-r"],
            revs: vec![Revspec::from(p.clone()), Revspec::from(oid.clone())],
        };
        match parent {
            DiffParent::First => Ok(DiffPlan::Single(first_parent_form(oid))),
            DiffParent::Oid(p) => Ok(DiffPlan::Single(against(p))),
            DiffParent::All => {
                let commit = match self.log.commit(repo, oid, opts).await {
                    Ok(c) => c,
                    Err(e) if e.code() == ErrorCode::NotFound => {
                        return Err(read_engine_error!(
                            ErrorCode::UnknownRevision,
                            "diff.commit",
                            "Unknown commit {oid}.",
                            oid = oid.as_str()
                        ));
                    }
                    Err(e) => return Err(e),
                };
                match commit.parents.split_first() {
                    Some((first, others)) if !others.is_empty() => Ok(DiffPlan::Combined(
                        against(first),
                        others.iter().map(against).collect(),
                    )),
                    _ => Ok(DiffPlan::Single(first_parent_form(oid))),
                }
            }
        }
    }

    async fn head_born(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<bool> {
        let b = read_command(&self.ctx, Some(repo))
            .sub("rev-parse")
            .flag("--verify")
            .flag("-q")
            .rev(&rev("HEAD^{commit}")?)
            .expect_exit(&[0, 1]);
        Ok(run_git(&self.ctx, &b, opts).await?.exit_code == 0)
    }

    async fn plan_summary(
        &self,
        repo: &RepositoryInfo,
        plan: &DiffPlan,
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> Result<Vec<FileDiffSummary>> {
        let (first, rest) = match plan {
            DiffPlan::Single(form) => return self.summary_of(repo, form.clone(), diff, opts).await,
            DiffPlan::Combined(first, rest) => (first, rest),
        };
        let forms: Vec<DiffForm> = std::iter::once(first.clone())
            .chain(rest.iter().cloned())
            .collect();
        let per_parent = map_limit(&forms, DIFF_CONCURRENCY, |form, _| {
            self.summary_of(repo, form.clone(), diff, opts)
        })
        .await?;
        let mut parents = per_parent.into_iter();
        let first_files = parents.next().unwrap_or_default();
        let others: Vec<HashSet<RepoRelativePath>> = parents
            .map(|files| files.into_iter().map(|f| f.path).collect())
            .collect();
        Ok(first_files
            .into_iter()
            .filter(|f| others.iter().all(|s| s.contains(&f.path)))
            .collect())
    }

    /// `--raw -z --numstat` of one form.
    async fn summary_of(
        &self,
        repo: &RepositoryInfo,
        form: DiffForm,
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> Result<Vec<FileDiffSummary>> {
        let run = run_git(
            &self.ctx,
            &self.command(repo, &form, diff, Mode::Summary, &[]),
            opts,
        )
        .await?;
        DiffRawParser::new().parse_all(&run.stdout)
    }

    /// The paths of a patch of `paths` (all files when empty). With rename or copy detection
    /// the old path of a renamed or copied file is added so git can pair them; a combined plan
    /// is restricted to the files that differ from every parent. `None` when nothing remains.
    async fn patch_paths(
        &self,
        repo: &RepositoryInfo,
        plan: &DiffPlan,
        paths: &[RepoRelativePath],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> Result<Option<Vec<RepoRelativePath>>> {
        let detects = diff.renames != Some(false) || diff.copies == Some(true);
        if matches!(plan, DiffPlan::Single(_)) && (paths.is_empty() || !detects) {
            return Ok(Some(paths.to_vec()));
        }
        let summary = self.plan_summary(repo, plan, diff, opts).await?;
        let wanted: Option<HashSet<&RepoRelativePath>> =
            (!paths.is_empty()).then(|| paths.iter().collect());
        let mut seen: HashSet<RepoRelativePath> = HashSet::new();
        let mut out: Vec<RepoRelativePath> = Vec::new();
        let mut add = |p: &RepoRelativePath| {
            if seen.insert(p.clone()) {
                out.push(p.clone());
            }
        };
        for f in &summary {
            if wanted.as_ref().is_some_and(|w| !w.contains(&f.path)) {
                continue;
            }
            add(&f.path);
            if let Some(orig) = &f.orig_path {
                add(orig);
            }
        }
        Ok((!out.is_empty()).then_some(out))
    }

    /// Streams the unified patches of one form, limited to `paths` (all files when empty).
    fn patch_stream(
        &self,
        repo: &RepositoryInfo,
        form: &DiffForm,
        paths: &[RepoRelativePath],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileDiff> {
        let command = self.command(repo, form, diff, Mode::Patch, paths);
        let parser = UnifiedDiffParser::new(UnifiedDiffParserOptions {
            max_bytes_per_file: diff
                .max_bytes
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
        });
        stream_parsed(
            &self.ctx,
            move || command.try_build(),
            parser,
            StreamPipeline::identity(),
            opts,
        )
    }

    /// The git command of one form, as a summary or as a patch limited to `paths`.
    fn command(
        &self,
        repo: &RepositoryInfo,
        form: &DiffForm,
        diff: &DiffOptions,
        mode: Mode,
        paths: &[RepoRelativePath],
    ) -> GitCommandBuilder {
        let mut b = read_command(&self.ctx, Some(repo)).sub(form.sub);
        for f in form.flags {
            b = b.flag(f);
        }
        if form.sub == "diff-tree" {
            b = b.flag("--no-commit-id");
            if form.revs.len() == 1 {
                b = b.flag("--root").flag("--diff-merges=first-parent");
            }
        }
        b = with_options(&b, diff, mode);
        if mode == Mode::Summary {
            b = b.flag("--raw").flag("-z").flag("--numstat");
        } else {
            b = b
                .flag("-p")
                .flag("--src-prefix=a/")
                .flag("--dst-prefix=b/")
                .flag("--submodule=short");
            if let Some(context) = diff.context {
                b = b.flag(&format!("-U{context}"));
            }
        }
        for r in &form.revs {
            b = b.rev(r);
        }
        let specs: Vec<Pathspec> = paths.iter().map(|p| Pathspec::new(p.as_str())).collect();
        b.pathspecs(&specs)
    }
}

fn not_in_diff(path: &RepoRelativePath) -> gitaverse_kernel::AppError {
    read_engine_error!(
        ErrorCode::NotFound,
        "diff.path",
        "The path {path} is not part of this diff.",
        path = path.as_str()
    )
}

impl DiffPort for DiffCli {
    fn summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        Box::pin(self.core.summary(repo, spec, diff, opts))
    }

    fn file<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        path: &'a RepoRelativePath,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FileDiff>> {
        Box::pin(self.core.file(repo, spec, path, diff, opts))
    }

    fn patch(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        paths: &[RepoRelativePath],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileDiff> {
        let core = Arc::clone(&self.core);
        let repo = repo.clone();
        let spec = spec.clone();
        let paths = paths.to_vec();
        let diff = *diff;
        // Planning (and the rename expansion) runs git, so it happens on the first poll.
        forward_stream(
            move |call: CallOptions| async move {
                let plan = core.plan(&repo, &spec, &call).await?;
                let Some(scoped) = core.patch_paths(&repo, &plan, &paths, &diff, &call).await?
                else {
                    return Ok(settled_stream(Ok(StreamSummary {
                        count: 0,
                        partial: false,
                    })));
                };
                Ok(core.patch_stream(&repo, plan.first(), &scoped, &diff, &call))
            },
            opts,
        )
    }

    fn combined_summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        Box::pin(self.core.combined_summary(repo, oids, diff, opts))
    }
}
