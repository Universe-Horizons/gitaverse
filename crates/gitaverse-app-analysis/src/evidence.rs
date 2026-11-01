//! The deterministic evidence of a change: [`code_evidence`](gitaverse_code_evidence) run one
//! file at a time on the blocking pool (each syntax tree is dropped before the next parse), the
//! dependent search over unchanged Rust files, and the pruning that keeps ids stable when files
//! are left out to fit the token budget.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_change_map::LayerMap;
use gitaverse_code_evidence::{
    Budget, ChangedFile, Dependent, EvId, Evidence, FileFacts, Language, assign_dependent_ids,
    extract_file, link, match_dependents, rank_dependents,
};
use gitaverse_domain::{RepoRelativePath, RepositoryInfo, Revspec, TreeEntryType};
use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use gitaverse_ports::{BlobReadOptions, GitEngine};

use crate::collect::CollectedFile;
use crate::model::Cuts;
use crate::secrets::{scan_text, secret_path_rule};

/// Runs blocking work off the async executor (the host passes the `blocking` pool; libraries
/// never spawn threads themselves).
pub trait BlockingPool: Send + Sync {
    /// Runs `job` and resolves when it finished.
    fn run(&self, job: Box<dyn FnOnce() + Send + 'static>) -> BoxFuture<'static, ()>;
}

/// Runs jobs on the calling task (tests, and hosts without a pool).
#[derive(Debug, Default, Clone, Copy)]
pub struct InlinePool;

impl BlockingPool for InlinePool {
    fn run(&self, job: Box<dyn FnOnce() + Send + 'static>) -> BoxFuture<'static, ()> {
        job();
        Box::pin(std::future::ready(()))
    }
}

/// Dependent search: at most this many files read.
pub const MAX_DEPENDENT_FILES: usize = 2_000;
/// Dependent search: at most this many bytes read.
pub const MAX_DEPENDENT_BYTES: u64 = 32 * 1024 * 1024;
/// Dependent search: at most this many candidates listed.
pub const MAX_DEPENDENTS: usize = 50;
/// The largest single file searched.
const MAX_DEPENDENT_FILE_BYTES: u64 = 1024 * 1024;

/// Extracts the evidence of `files`, one file per pool job.
pub async fn extract(
    pool: &dyn BlockingPool,
    files: &[CollectedFile],
    layers: &Arc<LayerMap>,
    budget: Budget,
) -> Evidence {
    let mut facts: Vec<FileFacts> = Vec::with_capacity(files.len());
    for f in files {
        let slot: Arc<Mutex<Option<FileFacts>>> = Arc::default();
        let out = Arc::clone(&slot);
        let file = f.clone();
        let layers = Arc::clone(layers);
        pool.run(Box::new(move || {
            let changed = ChangedFile {
                path: &file.path,
                orig_path: file.orig_path.as_deref(),
                status: file.status,
                old_text: file.old_text.as_deref(),
                new_text: file.new_text.as_deref(),
                hunks: &file.hunks,
            };
            let result = extract_file(&changed, &layers, &budget);
            *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
        }))
        .await;
        if let Some(result) = slot.lock().unwrap_or_else(PoisonError::into_inner).take() {
            facts.push(result);
        }
    }
    link(facts, &budget)
}

/// Searches the unchanged Rust files of `rev` for code that depends on the changed public
/// symbols. Every candidate passes the same filters as the diff: ignored, secret-path and
/// submodule entries are never read; a binary file or one with a credential-looking line is
/// skipped entirely.
///
/// # Errors
///
/// The engine's errors, `Cancelled`, and `PreconditionFailed` (`ignore_check_failed`) when the
/// ignore rules cannot be checked.
pub async fn dependents(
    engine: &GitEngine,
    repo: &RepositoryInfo,
    rev: &Revspec,
    evidence: &Evidence,
    cuts: &mut Cuts,
    opts: &CallOptions,
) -> Result<Vec<Dependent>> {
    let queries: Vec<_> = evidence
        .queries
        .iter()
        .filter(|q| q.language == Language::Rust)
        .collect();
    if queries.is_empty() {
        return Ok(Vec::new());
    }
    let changed: HashSet<&str> = evidence.files.iter().map(|f| &*f.path).collect();
    // Breadth-first walk of the tree, Rust files only.
    let mut dirs: Vec<Option<RepoRelativePath>> = vec![None];
    let mut paths: Vec<String> = Vec::new();
    while let Some(dir) = dirs.pop() {
        opts.cancel.check()?;
        let entries = engine.blob.ls_tree(repo, rev, dir.as_ref(), opts).await?;
        for e in entries {
            let p = e.path.as_str();
            match e.entry_type {
                TreeEntryType::Tree => {
                    let name = p.rsplit('/').next().unwrap_or(p);
                    if !matches!(name, "target" | ".git" | "node_modules") {
                        dirs.push(Some(e.path.clone()));
                    }
                }
                TreeEntryType::Commit => {}
                TreeEntryType::Blob => {
                    if p.rsplit_once('.')
                        .is_some_and(|(_, e)| e.eq_ignore_ascii_case("rs"))
                        && !changed.contains(p)
                        && secret_path_rule(p).is_none()
                        && e.size.is_none_or(|s| s <= MAX_DEPENDENT_FILE_BYTES)
                    {
                        if paths.len() >= MAX_DEPENDENT_FILES {
                            cuts.dependents_files_capped = true;
                        } else {
                            paths.push(p.to_owned());
                        }
                    }
                }
            }
        }
    }
    paths.sort();
    let ignored: HashSet<String> = engine
        .status
        .ignored_paths(repo, &paths, opts)
        .await
        .map_err(|e| crate::errors::ignore_check_failed(&e))?
        .into_iter()
        .collect();
    let mut bytes = 0_u64;
    let mut hits = Vec::new();
    for p in paths.iter().filter(|p| !ignored.contains(*p)) {
        opts.cancel.check()?;
        if bytes >= MAX_DEPENDENT_BYTES {
            cuts.dependents_bytes_capped = true;
            break;
        }
        let Ok(path) = RepoRelativePath::parse(p) else {
            continue;
        };
        let Ok(blob) = engine
            .blob
            .read(
                repo,
                rev,
                &path,
                &BlobReadOptions {
                    max_bytes: Some(MAX_DEPENDENT_FILE_BYTES),
                },
                opts,
            )
            .await
        else {
            continue;
        };
        bytes += u64::try_from(blob.bytes.len()).unwrap_or(u64::MAX);
        if blob.truncated || blob.info.is_binary {
            continue;
        }
        let Ok(text) = String::from_utf8(blob.bytes) else {
            continue;
        };
        if scan_text(&text).is_some() {
            continue;
        }
        for q in &queries {
            for h in match_dependents(q, p, &text) {
                hits.push((q.symbol.clone(), h));
            }
        }
    }
    let mut ranked = rank_dependents(hits);
    if ranked.len() > MAX_DEPENDENTS {
        cuts.dependents_ids_capped = true;
        ranked.truncate(MAX_DEPENDENTS);
    }
    Ok(assign_dependent_ids(ranked, 1))
}

/// Removes the files `drop` and every record that belongs to them or touches them (hunks,
/// symbols, links, queries and dependents). The other ids keep their numbers.
pub fn prune<S: std::hash::BuildHasher>(
    evidence: &mut Evidence,
    dependents: &mut Vec<Dependent>,
    drop: &HashSet<Arc<str>, S>,
) {
    let gone_files: HashSet<EvId> = evidence
        .files
        .iter()
        .filter(|f| drop.contains(&f.path))
        .map(|f| f.id.clone())
        .collect();
    evidence.files.retain(|f| !gone_files.contains(&f.id));
    evidence.hunks.retain(|h| !gone_files.contains(&h.file));
    let gone_symbols: HashSet<EvId> = evidence
        .symbols
        .iter()
        .filter(|s| gone_files.contains(&s.file))
        .map(|s| s.id.clone())
        .collect();
    evidence.symbols.retain(|s| !gone_symbols.contains(&s.id));
    let gone = |id: &EvId| gone_files.contains(id) || gone_symbols.contains(id);
    evidence
        .links
        .retain(|l| !gone(&l.from) && !gone(&l.to) && !gone_files.contains(&l.at.file));
    evidence
        .queries
        .retain(|q| !gone_symbols.contains(&q.symbol));
    for f in &mut evidence.files {
        if f.tests_of.as_ref().is_some_and(gone) {
            f.tests_of = None;
        }
    }
    for h in &mut evidence.hunks {
        h.symbols.retain(|s| !gone_symbols.contains(s));
    }
    dependents.retain(|d| !gone_symbols.contains(&d.symbol));
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::assert_is_empty,
        reason = "plain emptiness assertions read best in tests"
    )]

    use std::sync::atomic::{AtomicUsize, Ordering};

    use gitaverse_domain::{DiffLine, DiffLineKind, DiffStatus, Hunk, HunkHeader};

    use super::*;

    struct Counting(AtomicUsize);

    impl BlockingPool for Counting {
        fn run(&self, job: Box<dyn FnOnce() + Send + 'static>) -> BoxFuture<'static, ()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            job();
            Box::pin(std::future::ready(()))
        }
    }

    fn file(
        path: &str,
        old: &str,
        new: &str,
        lines: &[(DiffLineKind, &str, u32)],
    ) -> CollectedFile {
        CollectedFile {
            path: Arc::from(path),
            orig_path: None,
            status: DiffStatus::Modified,
            hunks: vec![Hunk {
                header: HunkHeader {
                    old_start: 1,
                    old_lines: 1,
                    new_start: 1,
                    new_lines: 1,
                    section: None,
                },
                lines: lines
                    .iter()
                    .map(|(k, t, n)| DiffLine {
                        kind: *k,
                        text: (*t).to_owned(),
                        old_no: (*k != DiffLineKind::Add).then_some(*n),
                        new_no: (*k != DiffLineKind::Del).then_some(*n),
                        no_newline: None,
                    })
                    .collect(),
            }],
            old_text: Some(old.to_owned()),
            new_text: Some(new.to_owned()),
            layer: Arc::from("Core"),
        }
    }

    fn two_files() -> Vec<CollectedFile> {
        vec![
            file(
                "crates/a/src/lib.rs",
                "pub fn alpha() {}\n",
                "pub fn alpha(x: u32) {}\n",
                &[
                    (DiffLineKind::Del, "pub fn alpha() {}", 1),
                    (DiffLineKind::Add, "pub fn alpha(x: u32) {}", 1),
                ],
            ),
            file(
                "crates/b/src/lib.rs",
                "pub fn beta() {}\n",
                "pub fn beta() { alpha(1) }\n",
                &[
                    (DiffLineKind::Del, "pub fn beta() {}", 1),
                    (DiffLineKind::Add, "pub fn beta() { alpha(1) }", 1),
                ],
            ),
        ]
    }

    #[test]
    fn extracts_one_file_per_pool_job() {
        let pool = Counting(AtomicUsize::new(0));
        let layers = Arc::new(LayerMap::default_rules());
        let ev = futures_lite::future::block_on(extract(
            &pool,
            &two_files(),
            &layers,
            Budget::default(),
        ));
        assert_eq!(pool.0.load(Ordering::SeqCst), 2);
        assert_eq!(ev.files.len(), 2);
        assert!(!ev.symbols.is_empty());
    }

    #[test]
    fn pruning_removes_a_file_and_everything_touching_it_without_renumbering() {
        let layers = Arc::new(LayerMap::default_rules());
        let mut ev = futures_lite::future::block_on(extract(
            &InlinePool,
            &two_files(),
            &layers,
            Budget::default(),
        ));
        let keep: Vec<String> = ev
            .files
            .iter()
            .filter(|f| &*f.path == "crates/b/src/lib.rs")
            .map(|f| f.id.as_str().to_owned())
            .collect();
        let kept_hunks: Vec<String> = ev
            .hunks
            .iter()
            .filter(|h| keep.contains(&h.file.as_str().to_owned()))
            .map(|h| h.id.as_str().to_owned())
            .collect();
        let mut deps = Vec::new();
        prune(
            &mut ev,
            &mut deps,
            &[Arc::from("crates/a/src/lib.rs")]
                .into_iter()
                .collect::<HashSet<Arc<str>>>(),
        );
        assert_eq!(
            ev.files.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            keep
        );
        assert_eq!(
            ev.hunks
                .iter()
                .map(|h| h.id.as_str().to_owned())
                .collect::<Vec<_>>(),
            kept_hunks
        );
        assert!(
            ev.symbols
                .iter()
                .all(|s| keep.contains(&s.file.as_str().to_owned()))
        );
        let ids: HashSet<&EvId> = ev
            .symbols
            .iter()
            .map(|s| &s.id)
            .chain(ev.files.iter().map(|f| &f.id))
            .collect();
        assert!(
            ev.links
                .iter()
                .all(|l| ids.contains(&l.from) && ids.contains(&l.to))
        );
    }
}
