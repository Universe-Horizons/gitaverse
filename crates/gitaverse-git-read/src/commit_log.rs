//! `CommitLogCli`: [`CommitLogPort`] over `git log` (details tier and search), `git rev-parse`,
//! `git merge-base` and `git for-each-ref --contains`. Port of `read/commit-log.ts`.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use gitaverse_domain::{Commit, CommitSummary, Oid, RefName, RepositoryInfo, Revspec};
use gitaverse_git_exec::{GitCommandBuilder, js_regex};
use gitaverse_git_parsers::{
    CommitRecordParser, CommitRecordParserOptions, FormatSpec, StreamingParser,
};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result, ResultStream};
use gitaverse_ports::{CommitLogPort, CommitQuery, CommitRefs, CommitTextField, ContainingRefKind};

use crate::internal::{
    ReadContext, StreamPipeline, decode_text, escape_ere, git_count, is_abort, lines, read_command,
    run_git, settled_stream, stream_parsed,
};
use crate::read_engine_error;
use crate::refs::INTERNAL_REF_PREFIX;

fn containing_prefix(kind: ContainingRefKind) -> &'static str {
    match kind {
        ContainingRefKind::Branch => "refs/heads/",
        ContainingRefKind::Remote => "refs/remotes/",
        ContainingRefKind::Tag => "refs/tags/",
    }
}

fn to_summary(c: Commit) -> CommitSummary {
    CommitSummary {
        oid: c.oid,
        parents: c.parents,
        author: c.author,
        committed: Some(c.committer.time),
        subject: c.subject,
    }
}

/// A `^{commit}` peel of `rev` (still a revision; the builder re-validates it).
pub(crate) fn peeled(rev: &Revspec) -> Result<Revspec> {
    Revspec::parse(&format!("{rev}^{{commit}}"))
}

/// The ref namespaces `--all` leaves out of history: Gitaverse's own refs, `git notes` (a
/// notes commit is not project history) and the prefetch refs `git maintenance` writes.
fn history_excluded_refs() -> [String; 3] {
    [
        format!("{INTERNAL_REF_PREFIX}*"),
        "refs/notes/*".to_owned(),
        "refs/prefetch/*".to_owned(),
    ]
}

fn head_rev() -> Result<Revspec> {
    Revspec::parse("HEAD")
}

fn missing_commit(oid: &str) -> AppError {
    read_engine_error!(
        ErrorCode::NotFound,
        "commit.missing",
        "The commit {oid} does not exist.",
        oid = oid
    )
}

fn invalid_pattern() -> AppError {
    read_engine_error!(
        ErrorCode::InvalidArgument,
        "search.regex",
        "The search pattern is not valid."
    )
}

fn text_haystack(c: &Commit, field: CommitTextField) -> String {
    match field {
        CommitTextField::Message if c.body.is_empty() => c.subject.clone(),
        CommitTextField::Message => format!("{}\n\n{}", c.subject, c.body),
        CommitTextField::Author => format!("{} <{}>", c.author.name, c.author.email),
        CommitTextField::Committer => format!("{} <{}>", c.committer.name, c.committer.email),
    }
}

type Matcher = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// A text matcher: a substring test, or a (JavaScript-flavoured) regular expression.
fn compile(text: &str, regex: bool) -> Result<Matcher> {
    if !regex {
        let needle = text.to_owned();
        return Ok(Box::new(move |s: &str| s.contains(&needle)));
    }
    let re = js_regex(text, false).map_err(|_| invalid_pattern())?;
    Ok(Box::new(move |s: &str| re.is_match(s)))
}

type Filter = Box<dyn Fn(&Commit) -> bool + Send + Sync>;

/// A search translated into git options plus an optional client-side filter.
struct SearchPlan {
    query: CommitQuery,
    message_only: bool,
    /// `None` when every filter runs inside git (then git applies limit and skip).
    filter: Option<Filter>,
}

/// Translates a query into git options plus an optional client-side filter. The message text,
/// authors, pickaxe, paths and dates run inside git; text in author/committer fields and the
/// object id prefix are matched here (git cannot OR a header pattern with the message).
fn plan_search(q: &CommitQuery) -> Result<SearchPlan> {
    let prefix = q.sha_prefix.as_ref().map(|p| p.to_ascii_lowercase());
    if let Some(p) = &prefix
        && (p.is_empty() || p.len() > 64 || !p.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(read_engine_error!(
            ErrorCode::InvalidArgument,
            "search.shaPrefix",
            "The id prefix is not hexadecimal."
        ));
    }
    let regex = q.grep_regex;
    let fields: Vec<CommitTextField> = q
        .text_in
        .clone()
        .unwrap_or_else(|| vec![CommitTextField::Message]);
    let message_only = fields.as_slice() == [CommitTextField::Message];
    let mut filters: Vec<Filter> = Vec::new();
    if let Some(text) = &q.text {
        let test = compile(text, regex)?;
        if !message_only {
            let fields = fields.clone();
            filters.push(Box::new(move |c: &Commit| {
                fields.iter().any(|f| test(&text_haystack(c, *f)))
            }));
        }
    }
    if let Some(p) = &q.pickaxe
        && p.regex
        && js_regex(&p.text, false).is_err()
    {
        return Err(invalid_pattern());
    }
    for a in &q.authors {
        if js_regex(a, false).is_err() {
            return Err(invalid_pattern());
        }
    }
    if let Some(prefix) = prefix {
        filters.push(Box::new(move |c: &Commit| {
            c.oid.as_str().starts_with(&prefix)
        }));
    }
    let filter: Option<Filter> = if filters.is_empty() {
        None
    } else {
        Some(Box::new(move |c: &Commit| filters.iter().all(|f| f(c))))
    };
    Ok(SearchPlan {
        query: q.clone(),
        message_only,
        filter,
    })
}

impl SearchPlan {
    fn build(&self, start: &GitCommandBuilder) -> Result<GitCommandBuilder> {
        let q = &self.query;
        // Patterns are extended regular expressions (fixed text is escaped), like JS RegExp.
        let mut b = start.flag("--extended-regexp");
        if let Some(text) = &q.text
            && self.message_only
        {
            let pattern = if q.grep_regex {
                text.clone()
            } else {
                escape_ere(text)
            };
            b = b.opt("--grep", &pattern);
        }
        for a in &q.authors {
            b = b.opt("--author", a);
        }
        if let Some(p) = &q.pickaxe {
            b = b.opt(if p.regex { "-G" } else { "-S" }, &p.text);
        }
        if let Some(since) = q.since {
            b = b.opt("--since", &format!("@{since}"));
        }
        if let Some(until) = q.until {
            b = b.opt("--until", &format!("@{until}"));
        }
        if self.filter.is_none() {
            if let Some(limit) = q.limit {
                b = b.opt("--max-count", &git_count(limit));
            }
            if let Some(skip) = q.skip.filter(|s| *s > 0) {
                b = b.opt("--skip", &git_count(skip));
            }
        }
        match &q.refs {
            // `--exclude` applies to the next `--all`: Gitaverse's own refs, notes and
            // `git maintenance` prefetch refs never seed a search.
            Some(CommitRefs::All) => {
                for ns in history_excluded_refs() {
                    b = b.opt("--exclude", &ns);
                }
                b = b.flag("--all");
            }
            Some(CommitRefs::Revs(revs)) if !revs.is_empty() => {
                for r in revs {
                    b = b.rev(r);
                }
            }
            _ => b = b.rev(&head_rev()?),
        }
        Ok(b.pathspecs(&q.paths))
    }
}

/// Commit details, search and ancestry.
///
/// - `commit`/`commits`: one `git log --no-walk=unsorted --stdin` for any number of ids (no argv
///   length limit); missing ids are identified through the object pool (`NotFound` names the
///   first one, as does a non-commit id).
/// - `search`: `git log --date-order` with `--grep`/`--author`/`-S`/`-G`/dates/paths, see
///   `plan_search`; an unborn HEAD searched by default is an empty result. `CommitRefs::All`
///   walks all refs but Gitaverse's own, notes and `git maintenance` prefetch refs.
/// - `rev_parse`: `rev-parse --verify -q <rev>^{commit}` (`UnknownRevision` on exit 1).
/// - `merge_base` / `is_ancestor`: `merge-base [--is-ancestor]` (exit 1 is `None` / false).
/// - `containing_refs`: `for-each-ref --contains` (full names; symbolic refs and
///   `refs/gitaverse/*` skipped).
pub(crate) struct CommitLogCli {
    ctx: Arc<ReadContext>,
}

impl CommitLogCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self { ctx }
    }

    async fn commits_impl(
        &self,
        repo: &RepositoryInfo,
        oids: &[Oid],
        opts: &CallOptions,
    ) -> Result<Vec<Commit>> {
        if oids.is_empty() {
            return Ok(Vec::new());
        }
        let wanted: Vec<String> = oids
            .iter()
            .map(|o| o.as_str().to_ascii_lowercase())
            .collect();
        let mut seen = BTreeSet::new();
        let mut stdin = String::new();
        for oid in &wanted {
            if seen.insert(oid.as_str()) {
                stdin.push_str(oid);
                stdin.push('\n');
            }
        }
        let b = read_command(&self.ctx, Some(repo))
            .config("log.showSignature", "false")
            .sub("log")
            .flag("--no-walk=unsorted")
            .flag("-z")
            .opt(
                "--format",
                &FormatSpec::commit_full(&self.ctx.format_caps(), false).format,
            )
            .flag("--stdin")
            .stdin(stdin);
        let run = match run_git(&self.ctx, &b, opts).await {
            Ok(run) => run,
            Err(e) if is_abort(&e) => return Err(e),
            Err(e) => return Err(self.first_missing(repo, &wanted, Some(e), opts).await),
        };
        let parsed = CommitRecordParser::new(CommitRecordParserOptions { signatures: false })
            .parse_all(&run.stdout)?;
        let by_oid: HashMap<String, Commit> = parsed
            .into_iter()
            .map(|c| (c.oid.as_str().to_owned(), c))
            .collect();
        let mut out = Vec::with_capacity(wanted.len());
        for oid in &wanted {
            match by_oid.get(oid) {
                Some(c) => out.push(c.clone()),
                None => return Err(self.first_missing(repo, &wanted, None, opts).await),
            }
        }
        Ok(out)
    }

    /// `NotFound` for the first id that is not a commit, else `fallback` (or a `ParseError`).
    async fn first_missing(
        &self,
        repo: &RepositoryInfo,
        oids: &[String],
        fallback: Option<AppError>,
        opts: &CallOptions,
    ) -> AppError {
        let pool = self.ctx.pool(repo);
        for oid in oids {
            match pool.info(oid, opts).await {
                Ok(info) if info.object_type == "commit" => {}
                Ok(_) => return missing_commit(oid),
                Err(e) if matches!(e.code(), ErrorCode::NotFound | ErrorCode::UnknownRevision) => {
                    return missing_commit(oid);
                }
                Err(e) => return e,
            }
        }
        fallback.unwrap_or_else(|| {
            read_engine_error!(
                ErrorCode::ParseError,
                "commit.unlisted",
                "git did not report every commit."
            )
        })
    }

    async fn rev_parse_impl(
        &self,
        repo: &RepositoryInfo,
        rev: &Revspec,
        opts: &CallOptions,
    ) -> Result<Oid> {
        let b = read_command(&self.ctx, Some(repo))
            .sub("rev-parse")
            .flag("--verify")
            .flag("-q")
            .rev(&peeled(rev)?)
            .expect_exit(&[0, 1]);
        let run = run_git(&self.ctx, &b, opts).await?;
        let text = decode_text(&run.stdout);
        let text = text.trim();
        if run.exit_code == 1 || text.is_empty() {
            return Err(read_engine_error!(
                ErrorCode::UnknownRevision,
                "revParse.unknown",
                "Unknown revision {rev}.",
                rev = rev.as_str()
            ));
        }
        Oid::parse(text)
    }

    async fn merge_base_impl(
        &self,
        repo: &RepositoryInfo,
        a: &Revspec,
        b: &Revspec,
        opts: &CallOptions,
    ) -> Result<Option<Oid>> {
        let cmd = read_command(&self.ctx, Some(repo))
            .sub("merge-base")
            .rev(&peeled(a)?)
            .rev(&peeled(b)?)
            .expect_exit(&[0, 1]);
        let run = run_git(&self.ctx, &cmd, opts).await?;
        let text = decode_text(&run.stdout);
        let text = text.trim();
        if run.exit_code == 1 || text.is_empty() {
            return Ok(None);
        }
        Oid::parse(text).map(Some)
    }

    async fn is_ancestor_impl(
        &self,
        repo: &RepositoryInfo,
        a: &Revspec,
        b: &Revspec,
        opts: &CallOptions,
    ) -> Result<bool> {
        let cmd = read_command(&self.ctx, Some(repo))
            .sub("merge-base")
            .flag("--is-ancestor")
            .rev(&peeled(a)?)
            .rev(&peeled(b)?)
            .expect_exit(&[0, 1]);
        Ok(run_git(&self.ctx, &cmd, opts).await?.exit_code == 0)
    }

    async fn containing_refs_impl(
        &self,
        repo: &RepositoryInfo,
        oid: &Oid,
        kind: ContainingRefKind,
        opts: &CallOptions,
    ) -> Result<Vec<RefName>> {
        let cmd = read_command(&self.ctx, Some(repo))
            .sub("for-each-ref")
            .opt("--format", "%(refname)%00%(symref)")
            .opt("--contains", oid.as_str())
            .arg(containing_prefix(kind));
        let run = run_git(&self.ctx, &cmd, opts).await?;
        let text = decode_text(&run.stdout);
        let mut out = Vec::new();
        for line in lines(&text) {
            let mut parts = line.split('\0');
            let name = parts.next().unwrap_or_default();
            let symref = parts.next().unwrap_or_default();
            if !symref.is_empty() || name.starts_with(INTERNAL_REF_PREFIX) {
                continue;
            }
            if let Ok(r) = RefName::parse(name) {
                out.push(r);
            }
        }
        Ok(out)
    }

    /// `git rev-list --count --not [--exclude=<without>] --glob=refs/heads/* --remotes --tags
    /// --not <oid>`: the second `--not` ends the first, as the id comes after every option.
    async fn count_unreferenced_impl(
        &self,
        repo: &RepositoryInfo,
        oid: &Oid,
        without: Option<&RefName>,
        opts: &CallOptions,
    ) -> Result<u32> {
        let mut cmd = read_command(&self.ctx, Some(repo))
            .sub("rev-list")
            .flag("--count")
            .flag("--not");
        if let Some(name) = without {
            // Applies to the next `--glob` only. A ref name holds no glob characters.
            cmd = cmd.opt("--exclude", name.as_str());
        }
        let cmd = cmd
            .opt("--glob", "refs/heads/*")
            .flag("--remotes")
            .flag("--tags")
            .flag("--not")
            .arg(oid.as_str());
        let run = run_git(&self.ctx, &cmd, opts).await?;
        let text = decode_text(&run.stdout);
        text.trim().parse().map_err(|_| {
            AppError::internal(format!("git rev-list --count answered {:?}", text.trim()))
        })
    }
}

impl CommitLogPort for CommitLogCli {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        Box::pin(async move {
            let found = self
                .commits_impl(repo, std::slice::from_ref(oid), opts)
                .await?;
            found
                .into_iter()
                .next()
                .ok_or_else(|| missing_commit(oid.as_str()))
        })
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        Box::pin(self.commits_impl(repo, oids, opts))
    }

    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        let plan = match plan_search(query) {
            Ok(plan) => plan,
            Err(e) => return settled_stream(Err(e)),
        };
        let default_head = match &query.refs {
            None => true,
            Some(CommitRefs::Revs(revs)) => revs.is_empty(),
            Some(CommitRefs::All) => false,
        };
        let client_side = plan.filter.is_some();
        let skip = query.skip.filter(|_| client_side).map(u64::from);
        let limit = query.limit.filter(|_| client_side).map(u64::from);
        let ctx = Arc::clone(&self.ctx);
        let repo = repo.clone();
        let plan = Arc::new(plan);
        let build_plan = Arc::clone(&plan);
        let build = move || {
            let start = read_command(&ctx, Some(&repo))
                .config("log.showSignature", "false")
                .sub("log")
                .flag("-z")
                .opt(
                    "--format",
                    &FormatSpec::commit_full(&ctx.format_caps(), false).format,
                )
                .flag("--date-order");
            build_plan.build(&start)?.try_build()
        };
        let mut pipeline = StreamPipeline::new(move |c: Commit| match &plan.filter {
            Some(filter) if !filter(&c) => None,
            _ => Some(to_summary(c)),
        });
        pipeline.skip = skip;
        pipeline.limit = limit;
        // An unborn HEAD has no history: an empty result, not an unknown revision.
        pipeline.on_git_error = Some(Box::new(move |e, delivered| {
            (default_head && delivered == 0 && e.code() == ErrorCode::UnknownRevision).then_some(
                Ok(gitaverse_kernel::StreamSummary {
                    count: 0,
                    partial: false,
                }),
            )
        }));
        stream_parsed(
            &self.ctx,
            build,
            CommitRecordParser::new(CommitRecordParserOptions { signatures: false }),
            pipeline,
            opts,
        )
    }

    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        Box::pin(self.rev_parse_impl(repo, rev, opts))
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        Box::pin(self.merge_base_impl(repo, a, b, opts))
    }

    fn is_ancestor<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        Box::pin(self.is_ancestor_impl(repo, a, b, opts))
    }

    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        Box::pin(self.containing_refs_impl(repo, oid, kind, opts))
    }

    fn count_unreferenced<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        without: Option<&'a RefName>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<u32>> {
        Box::pin(self.count_unreferenced_impl(repo, oid, without, opts))
    }
}
