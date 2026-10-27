//! `DiffService`: two-phase diffs (file list, then hunks per file) with word-level intraline
//! changes (F-010, F-032, F-035). Port of `queries/diff-service.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures_lite::future::zip;
use gitaverse_app_session::{DiffValue, LIVE_CACHE_KEY_PREFIX};
use gitaverse_domain::{
    ChangeArea, Diff, DiffLine, DiffOptions, FileDiff, FileDiffSummary, Generations, IntralinePair,
    Oid, RepoRelativePath, Revspec, intraline_diff,
};
use gitaverse_kernel::{CallOptions, CancellationToken, Priority, Result, TimerSource};
use gitaverse_ports::{DiffParent, DiffSpec};
use serde::{Deserialize, Serialize};

use crate::internal::call::{invalid_argument, js_cmp, scoped, stable_key};
use crate::session_view::QuerySession;
use crate::types::QueryServiceDeps;

/// Options of [`DiffService::file`] (TS `FileDiffRequestOptions extends DiffOptions`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffRequestOptions {
    /// Compute word-level changes of paired deleted/added lines (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intraline: Option<bool>,
    /// What `git diff` reports.
    #[serde(flatten)]
    pub diff: DiffOptions,
}

/// A file diff with word-level changes. `words` indexes the concatenation of every hunk's
/// `lines` (hunk 0's lines first); pairs never cross a hunk. Absent for binary files, when
/// `intraline` is false, and empty for hunks above [`MAX_INTRALINE_HUNK_LINES`] lines (TS
/// `FileDiff & { words? }`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffView {
    /// The file diff.
    #[serde(flatten)]
    pub diff: FileDiff,
    /// The intraline pairs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<IntralinePair>>,
}

/// Options of [`DiffService::combined_summary`] (TS `CombinedSummaryOptions extends
/// DiffOptions`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CombinedSummaryOptions {
    /// Also include the uncommitted changes (HEAD → worktree), e.g. a selection with the WIP row.
    pub include_wip: bool,
    /// What `git diff` reports.
    #[serde(flatten)]
    pub diff: DiffOptions,
}

/// Hunks with more lines than this get no intraline pairs (bounded work per request).
pub const MAX_INTRALINE_HUNK_LINES: usize = 2000;

/// The `head`, `index` and `worktree` areas: what a live diff depends on.
const LIVE_AREAS: [ChangeArea; 3] = [ChangeArea::Head, ChangeArea::Index, ChangeArea::Worktree];

/// A spec whose object ids are resolved, with the cache key it may be stored under.
struct PlannedSpec {
    spec: DiffSpec,
    /// `None`: not cacheable (stash entries shift when stashes are pushed).
    key: Option<String>,
    live: bool,
}

/// Diff reads over a session (Facade).
///
/// - Diffs between commits are keyed by object ids (a `Range` is resolved to ids under a
///   snapshot read first) and cached in `SessionCaches::diffs` for the session's lifetime.
/// - Index and worktree diffs run as working-tree reads (preempted by writes, re-run after) and
///   are cached under `live:` keys that also carry the `head`/`index`/`worktree` generations, so
///   a stale entry is never served and the session drops them when those areas change.
/// - `file` adds intraline (word diff) pairs for each block of deleted lines followed by added
///   lines.
pub struct DiffService {
    clock: Option<Arc<dyn TimerSource>>,
}

impl std::fmt::Debug for DiffService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiffService").finish_non_exhaustive()
    }
}

impl Default for DiffService {
    fn default() -> Self {
        Self::new(QueryServiceDeps::default())
    }
}

/// `o` with `cancel` (the lock's, which follows the caller's).
fn with_cancel(o: &CallOptions, cancel: CancellationToken) -> CallOptions {
    CallOptions {
        cancel,
        ..o.clone()
    }
}

impl DiffService {
    /// A service with `deps`.
    pub fn new(deps: QueryServiceDeps) -> Self {
        Self { clock: deps.clock }
    }

    /// The files of a diff, without hunks.
    ///
    /// # Errors
    ///
    /// `UnknownRevision` for a missing commit or stash, `Unsupported` for a worktree diff in a
    /// bare repository, engine errors, `Cancelled`/`Timeout`.
    pub async fn summary(
        &self,
        session: &QuerySession,
        spec: &DiffSpec,
        opts: &DiffOptions,
        o: &CallOptions,
    ) -> Result<Diff> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                let plan = plan(session, spec, &scope).await?;
                let cache_key = plan
                    .key
                    .as_ref()
                    .map(|k| format!("summary:{k}:{}", stable_key(opts)));
                if let Some(key) = &cache_key
                    && let Some(DiffValue::Diff(hit)) = session.caches.diffs.get(key)
                {
                    return Ok(hit);
                }
                let seen = session.generations.current();
                let resolved = &plan.spec;
                let scope = &scope;
                let diff = if plan.live {
                    session
                        .lock
                        .worktree_read(
                            |token| async move {
                                session
                                    .engine
                                    .diff
                                    .summary(
                                        &session.info,
                                        resolved,
                                        opts,
                                        &with_cancel(scope, token),
                                    )
                                    .await
                            },
                            scope,
                        )
                        .await?
                } else {
                    session
                        .engine
                        .diff
                        .summary(&session.info, resolved, opts, scope)
                        .await?
                };
                store(
                    session,
                    cache_key.as_deref(),
                    DiffValue::Diff(diff.clone()),
                    plan.live,
                    &seen,
                );
                Ok(diff)
            },
        )
        .await
    }

    /// One file of a diff with its hunks (byte-capped by `opts.diff.max_bytes`, reported as
    /// `truncated`) and intraline pairs.
    ///
    /// # Errors
    ///
    /// `NotFound` when `path` is not part of the diff; see [`summary`](Self::summary).
    pub async fn file(
        &self,
        session: &QuerySession,
        spec: &DiffSpec,
        path: &RepoRelativePath,
        opts: &FileDiffRequestOptions,
        o: &CallOptions,
    ) -> Result<FileDiffView> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                let plan = plan(session, spec, &scope).await?;
                let intraline = opts.intraline.unwrap_or(true);
                let diff_opts = &opts.diff;
                let cache_key = plan
                    .key
                    .as_ref()
                    .map(|k| format!("file:{k}:{intraline}:{}:{path}", stable_key(diff_opts)));
                let view = |diff: FileDiff| {
                    if intraline {
                        with_words(diff)
                    } else {
                        FileDiffView { diff, words: None }
                    }
                };
                if let Some(key) = &cache_key
                    && let Some(DiffValue::File(hit)) = session.caches.diffs.get(key)
                {
                    return Ok(view(hit));
                }
                let seen = session.generations.current();
                let resolved = &plan.spec;
                let scope = &scope;
                let diff = if plan.live {
                    session
                        .lock
                        .worktree_read(
                            |token| async move {
                                session
                                    .engine
                                    .diff
                                    .file(
                                        &session.info,
                                        resolved,
                                        path,
                                        diff_opts,
                                        &with_cancel(scope, token),
                                    )
                                    .await
                            },
                            scope,
                        )
                        .await?
                } else {
                    session
                        .engine
                        .diff
                        .file(&session.info, resolved, path, diff_opts, scope)
                        .await?
                };
                store(
                    session,
                    cache_key.as_deref(),
                    DiffValue::File(diff.clone()),
                    plan.live,
                    &seen,
                );
                Ok(view(diff))
            },
        )
        .await
    }

    /// The union of the files changed by `oids` (each against its first parent; the first
    /// occurrence of a path wins), plus the uncommitted changes when `include_wip` (paths
    /// already listed keep the commit's entry), sorted by path.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an empty selection without WIP; see [`summary`](Self::summary).
    pub async fn combined_summary(
        &self,
        session: &QuerySession,
        oids: &[Oid],
        opts: &CombinedSummaryOptions,
        o: &CallOptions,
    ) -> Result<Diff> {
        scoped(
            o,
            self.clock.as_ref(),
            Priority::Interactive,
            |scope| async move {
                let diff_opts = &opts.diff;
                let mut seen: HashSet<&Oid> = HashSet::new();
                let unique: Vec<Oid> = oids
                    .iter()
                    .filter(|oid| seen.insert(*oid))
                    .cloned()
                    .collect();
                if unique.is_empty() && !opts.include_wip {
                    return Err(invalid_argument(
                        "error.diff.emptySelection",
                        "Select at least one commit to compare.",
                        &[],
                    ));
                }
                let empty = || Diff {
                    files: Vec::new(),
                    truncated: false,
                };
                let scope = &scope;
                let unique = &unique;
                let (commits, wip) = zip(
                    async move {
                        if unique.is_empty() {
                            Ok(empty())
                        } else {
                            session
                                .engine
                                .diff
                                .combined_summary(&session.info, unique, diff_opts, scope)
                                .await
                        }
                    },
                    async move {
                        if opts.include_wip && !session.info.is_bare {
                            self.summary(session, &DiffSpec::Head, diff_opts, scope)
                                .await
                        } else {
                            Ok(empty())
                        }
                    },
                )
                .await;
                let commits = commits?;
                let wip = wip?;
                let mut by_path: HashMap<String, FileDiffSummary> = HashMap::new();
                for f in commits.files.iter().chain(wip.files.iter()) {
                    by_path
                        .entry(f.path.as_str().to_owned())
                        .or_insert_with(|| f.clone());
                }
                let mut files: Vec<FileDiffSummary> = by_path.into_values().collect();
                files.sort_by(|a, b| js_cmp(a.path.as_str(), b.path.as_str()));
                Ok(Diff {
                    files,
                    truncated: commits.truncated || wip.truncated,
                })
            },
        )
        .await
    }
}

async fn plan(session: &QuerySession, spec: &DiffSpec, o: &CallOptions) -> Result<PlannedSpec> {
    let live = |base: String| {
        let g = session.generations.current();
        PlannedSpec {
            spec: spec.clone(),
            key: Some(format!(
                "{LIVE_CACHE_KEY_PREFIX}{base}:{}.{}.{}",
                g.head, g.index, g.worktree
            )),
            live: true,
        }
    };
    match spec {
        DiffSpec::Worktree => Ok(live("worktree".to_owned())),
        DiffSpec::Index => Ok(live("index".to_owned())),
        DiffSpec::Head => Ok(live("head".to_owned())),
        DiffSpec::CommitVsWorktree { oid } => Ok(live(format!("commitVsWorktree:{oid}"))),
        DiffSpec::Commit { oid, parent } => {
            let parent = match parent {
                None | Some(DiffParent::First) => "first".to_owned(),
                Some(DiffParent::All) => "all".to_owned(),
                Some(DiffParent::Oid(p)) => p.as_str().to_owned(),
            };
            Ok(PlannedSpec {
                spec: spec.clone(),
                key: Some(format!("commit:{oid}:{parent}")),
                live: false,
            })
        }
        DiffSpec::Stash { .. } => Ok(PlannedSpec {
            spec: spec.clone(),
            key: None,
            live: false,
        }),
        DiffSpec::Range { from, to } => {
            let (from, to) = session
                .lock
                .snapshot_read(
                    |token| async move {
                        let opts = with_cancel(o, token);
                        let opts = &opts;
                        let (a, b) = zip(
                            session.engine.log.rev_parse(&session.info, from, opts),
                            session.engine.log.rev_parse(&session.info, to, opts),
                        )
                        .await;
                        Ok((a?, b?))
                    },
                    o,
                )
                .await?;
            let key = format!("range:{from}..{to}");
            Ok(PlannedSpec {
                spec: DiffSpec::Range {
                    from: Revspec::from(from),
                    to: Revspec::from(to),
                },
                key: Some(key),
                live: false,
            })
        }
    }
}

fn store(
    session: &QuerySession,
    key: Option<&str>,
    value: DiffValue,
    live: bool,
    seen: &Generations,
) {
    let Some(key) = key else {
        return;
    };
    // A live read that raced with an index/worktree change is not stored.
    if live && session.generations.changed_since(seen, &LIVE_AREAS) {
        return;
    }
    session.caches.diffs.set(key, value);
}

/// The file diff with intraline pairs (indices into the concatenated hunk lines).
pub(crate) fn with_words(diff: FileDiff) -> FileDiffView {
    if diff.summary.binary {
        return FileDiffView { diff, words: None };
    }
    let mut words = Vec::new();
    let mut offset = 0;
    for hunk in &diff.hunks {
        let lines: &[DiffLine] = &hunk.lines;
        if lines.len() <= MAX_INTRALINE_HUNK_LINES {
            for p in intraline_diff(lines) {
                words.push(IntralinePair {
                    del_index: p.del_index + offset,
                    add_index: p.add_index + offset,
                    ..p
                });
            }
        }
        offset += lines.len();
    }
    FileDiffView {
        diff,
        words: Some(words),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_domain::{DiffLineKind, DiffStatus, FileEol, Hunk, HunkHeader, NoNewlineAtEof};

    fn line(kind: DiffLineKind, text: &str) -> DiffLine {
        DiffLine::new(kind, text)
    }

    fn base() -> FileDiff {
        FileDiff {
            summary: FileDiffSummary {
                path: RepoRelativePath::parse("x").unwrap(),
                orig_path: None,
                status: DiffStatus::Modified,
                similarity: None,
                additions: None,
                deletions: None,
                binary: false,
                mode_old: None,
                mode_new: None,
                submodule: None,
            },
            hunks: Vec::new(),
            eol: FileEol::Lf,
            truncated: false,
            no_newline_at_eof: NoNewlineAtEof {
                old: false,
                new: false,
            },
        }
    }

    fn hunk(lines: Vec<DiffLine>) -> Hunk {
        Hunk {
            header: HunkHeader {
                old_start: 1,
                old_lines: 1,
                new_start: 1,
                new_lines: 1,
                section: None,
            },
            lines,
        }
    }

    #[test]
    fn indexes_pairs_into_the_concatenated_lines_of_every_hunk_never_across_hunks() {
        use DiffLineKind::{Add, Context, Del};
        let d = with_words(FileDiff {
            hunks: vec![
                hunk(vec![line(Context, "c"), line(Del, "a b"), line(Add, "a c")]),
                hunk(vec![line(Del, "x"), line(Context, "k"), line(Add, "y")]),
                hunk(vec![line(Del, "p q"), line(Del, "r"), line(Add, "p z")]),
            ],
            ..base()
        });
        let pairs: Vec<(usize, usize)> = d
            .words
            .unwrap()
            .iter()
            .map(|w| (w.del_index, w.add_index))
            .collect();
        assert_eq!(pairs, [(1, 2), (6, 8)]);
    }

    #[test]
    fn skips_huge_hunks_and_binary_diffs_an_empty_diff_has_no_pairs() {
        let big: Vec<DiffLine> = (0..=MAX_INTRALINE_HUNK_LINES / 2)
            .flat_map(|i| {
                [
                    line(DiffLineKind::Del, &format!("a{i}")),
                    line(DiffLineKind::Add, &format!("b{i}")),
                ]
            })
            .collect();
        assert_eq!(
            with_words(FileDiff {
                hunks: vec![hunk(big)],
                ..base()
            })
            .words,
            Some(Vec::new())
        );
        let mut binary = base();
        binary.summary.binary = true;
        assert_eq!(with_words(binary).words, None);
        assert_eq!(with_words(base()).words, Some(Vec::new()));
    }

    #[test]
    fn request_options_serialise_flat_as_in_typescript() {
        let o = FileDiffRequestOptions {
            intraline: Some(false),
            diff: DiffOptions {
                renames: Some(true),
                ..DiffOptions::default()
            },
        };
        assert_eq!(
            serde_json::to_value(o).unwrap(),
            serde_json::json!({"intraline": false, "renames": true})
        );
        let c = CombinedSummaryOptions {
            include_wip: true,
            diff: DiffOptions::default(),
        };
        assert_eq!(
            serde_json::to_value(c).unwrap(),
            serde_json::json!({"includeWip": true})
        );
    }
}
