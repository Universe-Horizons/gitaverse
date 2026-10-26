//! `RefsCli`: [`RefsPort`] over `git for-each-ref` (cheap pass and enrichment), `git rev-list
//! --left-right --count` (ahead/behind fallback before git 2.41) and `git stash list`. Port of
//! `read/refs.ts`.

use std::collections::HashMap;
use std::sync::Arc;

use gitaverse_domain::{AheadBehind, Ref, RefName, RepositoryInfo, Revspec, StashRef};
use gitaverse_git_parsers::{
    ForEachRefParser, FormatSpec, RefEnrichName, StashListParser, StreamingParser,
};
use gitaverse_kernel::{BoxFuture, CallOptions, Priority, Result};
use gitaverse_ports::{RefEnrichField, RefListOptions, RefsPort};

use crate::internal::{
    ReadContext, aborted_result, decode_text, is_abort, map_limit, read_command, run_git,
    valid_pattern,
};

/// Namespace of Gitaverse's own refs (undo chain); never returned.
pub const INTERNAL_REF_PREFIX: &str = "refs/gitaverse/";

/// Concurrency of the lazy `rev-list` ahead/behind fallback.
const AHEAD_BEHIND_CONCURRENCY: usize = 4;

/// Above this many requested refs, `enrich` lists everything and filters, rather than passing
/// every name in argv (Windows limits a command line to 32 767 characters).
const MAX_PATTERN_ARGS: usize = 200;

fn is_internal(name: &str) -> bool {
    name.starts_with(INTERNAL_REF_PREFIX)
}

fn enrich_name(f: RefEnrichField) -> RefEnrichName {
    match f {
        RefEnrichField::Annotation => RefEnrichName::Annotation,
        RefEnrichField::AheadBehindHead => RefEnrichName::AheadBehindHead,
    }
}

/// Parses `rev-list --left-right --count` output (`^(\d+)\s+(\d+)\s*$`).
fn parse_counts(text: &str) -> Option<AheadBehind> {
    let mut parts = text.split_whitespace();
    let ahead = parts.next()?;
    let behind = parts.next()?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if parts.next().is_some()
        || !digits(ahead)
        || !digits(behind)
        || text.starts_with(char::is_whitespace)
    {
        return None;
    }
    Some(AheadBehind {
        ahead: ahead.parse().ok()?,
        behind: behind.parse().ok()?,
    })
}

/// Refs: the cheap pass (`list`), lazy enrichment and stash entries.
///
/// - `list`: one `for-each-ref` with the base atoms (name, object, peeled object, HEAD marker,
///   upstream and tracking, worktree); `refs/gitaverse/*` is filtered out.
/// - `enrich`: `annotation` from the tag atoms; `ahead_behind_head` from
///   `%(ahead-behind:HEAD)` when `capabilities.ahead_behind_format` (git 2.41+), otherwise one
///   `rev-list --left-right --count <ref>...HEAD` per ref at `Background` priority, at most 4
///   at a time. With an unborn HEAD there is nothing to compare with and `ahead_behind_head`
///   stays absent.
/// - `stashes`: `stash list -z`; a bare repository has none.
pub(crate) struct RefsCli {
    ctx: Arc<ReadContext>,
}

impl RefsCli {
    pub(crate) fn new(ctx: Arc<ReadContext>) -> Self {
        Self { ctx }
    }

    async fn list_impl(
        &self,
        repo: &RepositoryInfo,
        list: &RefListOptions,
        opts: &CallOptions,
    ) -> Result<Vec<Ref>> {
        for p in &list.patterns {
            valid_pattern("ref pattern", p)?;
        }
        let patterns: Vec<&str> = list.patterns.iter().map(String::as_str).collect();
        self.for_each_ref(repo, &patterns, &[], opts).await
    }

    async fn enrich_impl(
        &self,
        repo: &RepositoryInfo,
        refs: &[RefName],
        fields: &[RefEnrichField],
        opts: &CallOptions,
    ) -> Result<Vec<Ref>> {
        aborted_result(opts)?;
        for r in refs {
            valid_pattern("ref name", r.as_str())?;
        }
        let wanted: Vec<&str> = refs
            .iter()
            .map(RefName::as_str)
            .filter(|r| !is_internal(r))
            .collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let ahead_behind = fields.contains(&RefEnrichField::AheadBehindHead);
        let use_format = ahead_behind && self.ctx.caps.ahead_behind_format;
        let head_born = if ahead_behind {
            self.head_born(repo, opts).await?
        } else {
            true
        };
        let mut enrich = Vec::new();
        if fields.contains(&RefEnrichField::Annotation) {
            enrich.push(RefEnrichName::Annotation);
        }
        if use_format && head_born {
            enrich.push(enrich_name(RefEnrichField::AheadBehindHead));
        }
        let patterns: &[&str] = if wanted.len() > MAX_PATTERN_ARGS {
            &[]
        } else {
            &wanted
        };
        let listed = self.for_each_ref(repo, patterns, &enrich, opts).await?;
        let mut by_name: HashMap<String, Ref> = listed
            .into_iter()
            .map(|r| (r.name.as_str().to_owned(), r))
            .collect();
        let mut found: Vec<Ref> = Vec::new();
        for name in &wanted {
            if let Some(r) = by_name.get(*name) {
                found.push(r.clone());
            }
        }
        by_name.clear();
        if !ahead_behind || use_format || !head_born {
            return Ok(found);
        }
        let counted = map_limit(&found, AHEAD_BEHIND_CONCURRENCY, |r, _| {
            self.ahead_behind(repo, r, opts)
        })
        .await?;
        Ok(found
            .into_iter()
            .zip(counted)
            .map(|(mut r, ab)| {
                if ab.is_some() {
                    r.ahead_behind_head = ab;
                }
                r
            })
            .collect())
    }

    async fn stashes_impl(
        &self,
        repo: &RepositoryInfo,
        opts: &CallOptions,
    ) -> Result<Vec<StashRef>> {
        aborted_result(opts)?;
        // git refuses `stash` outside a work tree; a bare repository has no stash entries.
        if repo.is_bare {
            return Ok(Vec::new());
        }
        let b = read_command(&self.ctx, Some(repo))
            .sub("stash list")
            .flag("-z")
            .opt("--format", &FormatSpec::stash_list().format);
        let run = run_git(&self.ctx, &b, opts).await?;
        StashListParser::new().parse_all(&run.stdout)
    }

    async fn for_each_ref(
        &self,
        repo: &RepositoryInfo,
        patterns: &[&str],
        enrich: &[RefEnrichName],
        opts: &CallOptions,
    ) -> Result<Vec<Ref>> {
        let spec = FormatSpec::for_each_ref(&self.ctx.format_caps(), enrich);
        let mut b = read_command(&self.ctx, Some(repo))
            .sub("for-each-ref")
            .opt("--format", &spec.format);
        for p in patterns {
            b = b.arg(p);
        }
        let run = run_git(&self.ctx, &b, opts).await?;
        let parsed = ForEachRefParser::new(&spec.atoms)?.parse_all(&run.stdout)?;
        Ok(parsed
            .into_iter()
            .filter(|r| !is_internal(r.name.as_str()))
            .collect())
    }

    /// True when HEAD resolves to a commit (false for an unborn branch).
    async fn head_born(&self, repo: &RepositoryInfo, opts: &CallOptions) -> Result<bool> {
        let b = read_command(&self.ctx, Some(repo))
            .sub("rev-parse")
            .flag("--verify")
            .flag("-q")
            .rev(&Revspec::parse("HEAD^{commit}")?)
            .expect_exit(&[0, 1]);
        Ok(run_git(&self.ctx, &b, opts).await?.exit_code == 0)
    }

    /// `rev-list --left-right --count <ref>^{commit}...HEAD`: left = commits only in the ref
    /// (ahead), right = commits only in HEAD (behind). A ref that does not peel to a commit (a
    /// tag of a tree or blob) has no ahead/behind (`None`); cancellations and timeouts
    /// propagate.
    async fn ahead_behind(
        &self,
        repo: &RepositoryInfo,
        r: &Ref,
        opts: &CallOptions,
    ) -> Result<Option<AheadBehind>> {
        // A full ref name plus `^{commit}...HEAD` is a valid revision; the builder re-validates.
        let range = Revspec::parse(&format!("{}^{{commit}}...HEAD", r.name))?;
        let b = read_command(&self.ctx, Some(repo))
            .sub("rev-list")
            .flag("--left-right")
            .flag("--count")
            .rev(&range);
        let background = CallOptions {
            priority: Some(Priority::Background),
            ..opts.clone()
        };
        match run_git(&self.ctx, &b, &background).await {
            Ok(run) => Ok(parse_counts(&decode_text(&run.stdout))),
            Err(e) if is_abort(&e) => Err(e),
            Err(_) => Ok(None),
        }
    }
}

impl RefsPort for RefsCli {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        Box::pin(self.list_impl(repo, list, opts))
    }

    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        Box::pin(self.enrich_impl(repo, refs, fields, opts))
    }

    fn stashes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        Box::pin(self.stashes_impl(repo, opts))
    }
}

#[cfg(test)]
mod count_tests {
    use super::parse_counts;
    use gitaverse_domain::AheadBehind;

    #[test]
    fn rev_list_counts_parse_like_the_typescript_pattern() {
        assert_eq!(
            parse_counts("3\t4\n"),
            Some(AheadBehind {
                ahead: 3,
                behind: 4
            })
        );
        assert_eq!(parse_counts("x\t1\n"), None);
        assert_eq!(parse_counts("1\n"), None);
        assert_eq!(parse_counts(" 1 2"), None);
    }
}
