//! [`ArchitectureService`]: discovery of a folder, the saved model, the export and excerpts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gitaverse_app_analysis::{AnalysisSettingsSource, BlockingPool, ModelGateway, RepoResolver};
use gitaverse_app_settings::{SettingsReadOptions, SettingsService, setting};
use gitaverse_arch_detect::{Budget, DETECTORS_VERSION, DiscoverOptions, plan};
use gitaverse_arch_export::{Changes, FileChange, FileWrite, plan_export, render};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    ClockPort, DocumentStorePort, FileKind, FileSystemPort, GitEngine, SecureRandomPort,
};

use crate::ages::AgeLimits;
use crate::barrier::redact_matched;
use crate::cache::{FolderLookup, ModelCache, folder_key};
use crate::excerpt::{MAX_EXCERPT_BYTES, excerpt_of};
use crate::export::{
    README, check_documents, check_since, document_of, file_of, line_count, recommended,
    sane_prefs, target_of,
};
use crate::fingerprint::{Input, fingerprint};
use crate::flows::FlowsState;
use crate::model::{
    ArchDocument, ArchModel, Cut, ExportPrefs, SourceFile, TreeEntry, with_removed,
};
use crate::paths::{Root, check_relative, check_root, ensure_inside, invalid, is_binary};
use crate::records::{Discovered, Excerpt, ExportPlan, ExportRequest, Phase, Progress, SavedFile};
use crate::slots::Slots;
use crate::summary::QUICK_LIMITS;
use crate::walk::{
    LIMIT_UNREADABLE_DIRS, LIMIT_UNREADABLE_FILES, Limits, META_SLOTS, PROGRESS_EVERY, READ_SLOTS,
    Seen, cut, read, stat_planned, walk,
};

/// The limit of the cut made when the ignore rules of the repository cannot be read.
pub(crate) const LIMIT_IGNORE_RULES: &str = "ignore rules";

/// How recent (in milliseconds before its stats began) a planned file's modification may be for
/// a scan's model to be kept for reuse. A file written that recently may change again within
/// the granularity of its timestamp without its stat changing (git's racy rule); two seconds
/// also cover FAT's timestamps.
pub(crate) const RACY_MS: i64 = 2_000;

/// The repository-relative path of the saved model.
pub const SAVED_PATH: &str = ".gitaverse/architecture.json";

/// Where the layers of a repository's components come from (the settings service in the host;
/// a fixed value in tests).
pub trait ArchSettingsSource: Send + Sync {
    /// The layers of the folder at `root` (`ui.diffLayers` with the repository's override);
    /// `None` when the setting is unset or invalid.
    fn layers(&self, root: &str) -> Option<LayerMap>;
}

impl ArchSettingsSource for SettingsService {
    fn layers(&self, root: &str) -> Option<LayerMap> {
        let layers: Vec<(String, Vec<String>)> = self
            .get(setting::UI_DIFF_LAYERS, &SettingsReadOptions::repo(root))
            .into_iter()
            .map(|l| (l.name, l.patterns))
            .collect();
        if layers.is_empty() {
            return None;
        }
        LayerMap::from_spec(&layers).ok()
    }
}

/// What [`ArchitectureService`] needs.
#[derive(Clone)]
pub struct ArchitectureDeps {
    /// Files: the folder's tree, the saved model and the export.
    pub fs: Arc<dyn FileSystemPort>,
    /// Open repositories (their ignore rules).
    pub repos: Arc<dyn RepoResolver>,
    /// The layers of the components.
    pub settings: Arc<dyn ArchSettingsSource>,
    /// The app's documents (the cache of models, the flows results and the consent of flows).
    pub documents: Arc<dyn DocumentStorePort>,
    /// Timestamps.
    pub clock: Arc<dyn ClockPort>,
    /// Where discovery runs.
    pub pool: Arc<dyn BlockingPool>,
    /// The language model of "Analyse with Claude" (its backends, key and error mapping), which
    /// flows send through; `None`: flows are off.
    pub gateway: Option<Arc<ModelGateway>>,
    /// The analysis settings (`analysis.enabled`, the backend, the model, the effort, the
    /// limits and the consent threshold), which flows share.
    pub analysis_settings: Arc<dyn AnalysisSettingsSource>,
    /// Random bytes (the fence ids and plan ids of flows).
    pub random: Arc<dyn SecureRandomPort>,
}

impl std::fmt::Debug for ArchitectureDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArchitectureDeps")
    }
}

/// The architecture of a repository or a folder: discovery, the saved model, the export and
/// the cited lines of an evidence. Nothing is written until the caller asks
/// ([`write_saved`](Self::write_saved), [`export_write`](Self::export_write)), and nothing leaves
/// the computer.
pub struct ArchitectureService {
    pub(crate) deps: ArchitectureDeps,
    /// The cache of models by commit, and of ages answers.
    pub(crate) cache: ModelCache,
    /// The limits of [`ages`](Self::ages) (tests lower them).
    pub(crate) age_limits: AgeLimits,
    /// The walk of a quick read (tests lower them).
    pub(crate) quick_limits: Limits,
    /// The planned files read at once, by every scan and quick summary together
    /// ([`READ_SLOTS`]; tests lower them).
    pub(crate) read_slots: Slots,
    /// The stats of planned files and the listings of the walk in flight at once, by every
    /// scan and quick summary together ([`META_SLOTS`]; tests lower them).
    pub(crate) meta_slots: Slots,
    /// The app's build ([`with_build`](Self::with_build)); empty when the service was not told.
    pub(crate) build: Arc<str>,
    /// Flows: prepared plans, runs in flight and the cache of results.
    pub(crate) flows: FlowsState,
}

impl std::fmt::Debug for ArchitectureService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArchitectureService")
    }
}

impl ArchitectureService {
    /// A service over `deps`.
    pub fn new(deps: ArchitectureDeps) -> Self {
        let cache = ModelCache::new(Arc::clone(&deps.documents));
        let flows = FlowsState::new(Arc::clone(&deps.documents));
        Self {
            deps,
            cache,
            age_limits: AgeLimits::default(),
            quick_limits: QUICK_LIMITS,
            read_slots: Slots::new(READ_SLOTS),
            meta_slots: Slots::new(META_SLOTS),
            build: Arc::from(""),
            flows,
        }
    }

    /// The service, told the app's `build` (its version and commit). The last model of a
    /// working folder is reused only by the build that made it: models made by another build
    /// are never reused, so a new build reads every folder once again.
    #[must_use]
    pub fn with_build(mut self, build: impl Into<Arc<str>>) -> Self {
        self.build = build.into();
        self
    }

    /// The open repository `id`.
    ///
    /// # Errors
    ///
    /// `NotFound` (`architecture.repoNotOpen`) when it is not open.
    pub(crate) fn resolve(&self, id: &RepoId) -> Result<(RepositoryInfo, GitEngine)> {
        self.deps.repos.resolve(id).ok_or_else(not_open)
    }

    /// Discovers the working folder at `root` (absolute). `repo` is the open repository at
    /// `root`, whose ignore rules the walk follows. `progress` hears each phase and the files
    /// listed or read. The model is returned as discovered, beside what is on disk at
    /// [`SAVED_PATH`]: the saved document's overrides are not applied and its flows are not
    /// carried (the view model does both).
    ///
    /// The walk never enters a folder that `gitaverse_arch_detect::skip_dir` names, one that holds
    /// a `CACHEDIR.TAG` file, or one git ignores; symbolic links are neither followed nor read.
    /// It stops at 20,000 directories or 200,000 files. `.env` files are reduced to their names
    /// before anything else sees them, and every `matched` text of the model passes the
    /// credential rules once more. Every budget that is hit, every unreadable folder or file and
    /// ignore rules that could not be read are a cut of the model's coverage.
    ///
    /// Every planned file is stat-ed before any is read, and up to 32 files are read at once
    /// (with every other scan and quick summary), decided in plan order, so the result is the
    /// one of reading them one by one. The last model of each folder is kept in the app's
    /// documents with the fingerprint of the scan that made it (see `fingerprint.rs`: the
    /// tree, the rules and the stats of the planned files, never a file's content). When a
    /// scan's fingerprint equals the kept one, no planned file is read and no detector runs:
    /// the kept model is answered, after the progress a reading would have reported. A scan is
    /// kept only when nothing in it was unreadable, no file vanished while it was read, the
    /// ignore rules were read, and no planned file was modified within 2 seconds of its stats
    /// (`RACY_MS`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a relative path or a path that is not a folder; `NotFound` for a
    /// folder that does not exist; `Cancelled` when `opts` is cancelled; `Internal` for a defect
    /// of the assembler; the file system's errors for the folder itself.
    pub async fn discover(
        &self,
        root: &str,
        repo: Option<&RepoId>,
        progress: &(dyn Fn(Progress) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<Discovered> {
        self.discover_with(
            root,
            repo,
            Limits::default(),
            Budget::default(),
            true,
            progress,
            opts,
        )
        .await
    }

    /// [`discover`](Self::discover) that reads every planned file again: the model kept for the
    /// folder is not answered, even when its fingerprint matches (Refresh). Nothing the
    /// fingerprint leaves out can keep an old model then, such as a file rewritten in place with
    /// the same size and its old modification time put back. The new model is kept as a
    /// discovery's is.
    ///
    /// # Errors
    ///
    /// As [`discover`](Self::discover).
    pub async fn rediscover(
        &self,
        root: &str,
        repo: Option<&RepoId>,
        progress: &(dyn Fn(Progress) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<Discovered> {
        self.discover_with(
            root,
            repo,
            Limits::default(),
            Budget::default(),
            false,
            progress,
            opts,
        )
        .await
    }

    /// [`discover`](Self::discover) with the walk's `limits` and the plan's `budget`; `reuse`
    /// false reads every planned file again ([`rediscover`](Self::rediscover)).
    #[expect(
        clippy::too_many_arguments,
        reason = "the folder, its repository, the walk's limits, the plan's budget, the reuse, \
                  the progress and the options"
    )]
    pub(crate) async fn discover_with(
        &self,
        root: &str,
        repo: Option<&RepoId>,
        limits: Limits,
        budget: Budget,
        reuse: bool,
        progress: &(dyn Fn(Progress) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<Discovered> {
        let fs = self.deps.fs.as_ref();
        let clock = self.deps.clock.as_ref();
        let root = check_root(fs, root, opts).await?;
        let mut cuts: Vec<Cut> = Vec::new();
        let mut ignore_failed = false;
        let ignored = match repo {
            Some(id) => match self.ignored(&root, id, opts).await {
                Ok(ignored) => ignored,
                Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
                Err(e) => {
                    tracing::debug!(code = %e.code(), "architecture: the ignore rules cannot be read");
                    ignore_failed = true;
                    cuts.push(cut(
                        LIMIT_IGNORE_RULES,
                        "the repository's ignore rules could not be read, so ignored folders were walked"
                            .to_owned(),
                    ));
                    BTreeSet::new()
                }
            },
            None => BTreeSet::new(),
        };

        let walk_start = clock.monotonic();
        let walked = walk(
            &self.deps.fs,
            &root.path,
            &ignored,
            limits,
            &self.meta_slots,
            progress,
            opts,
        )
        .await?;
        let dirs_unreadable = walked
            .cuts
            .iter()
            .any(|c| &*c.limit == LIMIT_UNREADABLE_DIRS);
        cuts.extend(walked.cuts);
        let planned = plan(&walked.tree, &budget);
        cuts.extend(planned.cuts.iter().cloned());

        // Every stat comes after this instant, the reference of the racy rule.
        let stat_start = clock.monotonic();
        let stats_began = clock.now();
        let seen =
            stat_planned(&self.deps.fs, &root.path, &planned, &self.meta_slots, opts).await?;
        let layers = self.deps.settings.layers(&root.path.to_string_lossy());
        let key = folder_key(&root, limits, &budget, repo.is_some());
        let fingerprint = fingerprint(&Input {
            detectors: DETECTORS_VERSION,
            build: &self.build,
            root: &root,
            limits,
            budget: &budget,
            layers: layers.as_ref(),
            repo: repo.is_some(),
            ignored: &ignored,
            ignore_failed,
            tree: &walked.tree,
            cuts: &cuts,
            test_data_files: planned.test_data_files,
            wanted: &planned.wanted,
            seen: &seen,
        });
        let read_start = clock.monotonic();
        let lookup = if reuse {
            match self.cache.folder(&key, &fingerprint, opts).await {
                Ok(lookup) => lookup,
                Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
                Err(e) => {
                    tracing::debug!(code = %e.code(), "architecture: the folder's model cannot be read");
                    FolderLookup::default()
                }
            }
        } else {
            FolderLookup::default()
        };
        let reused = lookup.hit.is_some();
        let (model, redacted, detect_start) = if let Some((files_kept, model)) = lookup.hit {
            // Nothing changed: the progress of the reading, and the model it made.
            report_kept(files_kept, progress);
            opts.cancel.check()?;
            (model, 0, clock.monotonic())
        } else {
            let reading = read(
                &self.deps.fs,
                &root.path,
                &planned,
                &seen,
                &self.read_slots,
                budget.max_total_bytes,
                progress,
                opts,
            )
            .await?;
            let keep = !dirs_unreadable
                && !ignore_failed
                && !reading.vanished
                && !reading
                    .cuts
                    .iter()
                    .any(|c| &*c.limit == LIMIT_UNREADABLE_FILES)
                && settled(&seen, stats_began);
            cuts.extend(reading.cuts);
            opts.cancel.check()?;
            let detect_start = clock.monotonic();

            let files_kept = u32::try_from(reading.files.len()).unwrap_or(u32::MAX);
            progress(Progress {
                phase: Phase::Assembling,
                files: files_kept,
            });
            let options = DiscoverOptions {
                root_name: root.name(),
                layers,
                cuts,
                ..DiscoverOptions::default()
            };
            let mut model = self
                .run_discover(walked.tree, reading.files, options)
                .await?;
            let redacted = redact_matched(&mut model);
            opts.cancel.check()?;
            if keep {
                match self
                    .cache
                    .put_folder(&key, &fingerprint, files_kept, &model, lookup.version, opts)
                    .await
                {
                    Ok(_) => {}
                    Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
                    Err(e) => tracing::debug!(
                        code = %e.code(),
                        "architecture: the folder's model cannot be kept"
                    ),
                }
            }
            (model, redacted, detect_start)
        };
        let detect_end = clock.monotonic();

        let (saved, saved_document) = match self.read_saved_at(&root, opts).await {
            Ok(Some(document)) => (SavedFile::Present, Some(document)),
            Ok(None) => (SavedFile::Missing, None),
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) if e.code() == ErrorCode::Unsupported => {
                tracing::debug!(
                    key = e.message().key,
                    "architecture: the saved file is newer"
                );
                (SavedFile::Newer, None)
            }
            Err(e) => {
                tracing::debug!(
                    code = %e.code(),
                    key = e.message().key,
                    "architecture: the saved file cannot be used"
                );
                (SavedFile::Invalid, None)
            }
        };
        tracing::debug!(
            files_listed = model.coverage.files_listed,
            files_read = model.coverage.files_read,
            cuts = model.coverage.cuts.len(),
            redacted,
            saved = ?saved,
            reused,
            walk_ms = millis(stat_start.saturating_sub(walk_start)),
            stat_ms = millis(read_start.saturating_sub(stat_start)),
            read_ms = millis(detect_start.saturating_sub(read_start)),
            detect_ms = millis(detect_end.saturating_sub(detect_start)),
            "architecture discovered"
        );
        Ok(Discovered {
            model,
            saved,
            saved_document,
        })
    }

    /// The folders git ignores in the repository `id`, relative to `root` without a trailing
    /// `/`.
    async fn ignored(
        &self,
        root: &Root,
        id: &RepoId,
        opts: &CallOptions,
    ) -> Result<BTreeSet<String>> {
        let (info, engine) = self.resolve(id)?;
        let Some(worktree) = info.worktree.as_ref() else {
            return Err(AppError::new(
                ErrorCode::Unsupported,
                Message::new(
                    "architecture.bare",
                    "A bare repository has no working folder.",
                ),
            ));
        };
        let dirs = engine.status.ignored_directories(&info, opts).await?;
        let worktree = self
            .deps
            .fs
            .realpath(Path::new(worktree.as_str()), opts)
            .await?;
        // The root may be the worktree or a folder inside it.
        let Ok(inside) = root.real.strip_prefix(&worktree) else {
            return Ok(BTreeSet::new());
        };
        let prefix: String = inside
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        Ok(dirs
            .iter()
            .filter_map(|d| {
                let d = d.trim_end_matches('/');
                if prefix.is_empty() {
                    Some(d.to_owned())
                } else {
                    d.strip_prefix(&prefix)
                        .and_then(|rest| rest.strip_prefix('/'))
                        .map(str::to_owned)
                }
            })
            .filter(|d| !d.is_empty())
            .collect())
    }

    /// Runs the pure pipeline on the blocking pool (one job).
    pub(crate) async fn run_discover(
        &self,
        tree: Vec<TreeEntry>,
        files: Vec<SourceFile>,
        options: DiscoverOptions,
    ) -> Result<ArchModel> {
        let slot: Arc<Mutex<Option<Result<ArchModel>>>> = Arc::default();
        let out = Arc::clone(&slot);
        self.deps
            .pool
            .run(Box::new(move || {
                let model = gitaverse_arch_detect::discover(&tree, &files, &options);
                *out.lock().unwrap_or_else(PoisonError::into_inner) = Some(model);
            }))
            .await;
        let result = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        result.unwrap_or_else(|| Err(AppError::internal("the discovery job did not finish")))
    }

    /// The saved document of the folder at `root`; `None` when there is none.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.document.newer`) for a document written by a newer
    /// Gitaverse; `ParseError` for one that does not parse; `InvalidArgument` for a folder path
    /// that is not absolute or not a folder, and for a saved file outside the folder or behind a
    /// symbolic link; `NotFound` for a folder that does not exist; `Cancelled`; the file
    /// system's errors.
    pub async fn read_saved(&self, root: &str, opts: &CallOptions) -> Result<Option<ArchDocument>> {
        let root = check_root(self.deps.fs.as_ref(), root, opts).await?;
        self.read_saved_at(&root, opts).await
    }

    async fn read_saved_at(&self, root: &Root, opts: &CallOptions) -> Result<Option<ArchDocument>> {
        match self.read_text(root, SAVED_PATH, opts).await? {
            None => Ok(None),
            Some(text) => ArchDocument::from_json(&text).map(Some),
        }
    }

    /// The text of the repository-relative `rel` (already validated) after the checks of
    /// [`ensure_inside`]; `None` when there is no such file.
    async fn read_text(
        &self,
        root: &Root,
        rel: &str,
        opts: &CallOptions,
    ) -> Result<Option<String>> {
        let fs = self.deps.fs.as_ref();
        ensure_inside(fs, root, rel, opts).await?;
        let path = root.join(rel);
        if fs.stat(&path, opts).await?.is_none() {
            return Ok(None);
        }
        match fs.read_file(&path, opts).await {
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Writes `document` to [`SAVED_PATH`] in the folder at `root`, atomically. A document whose
    /// bytes equal the file's writes nothing.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.document.newer`) when the file on disk was written by a
    /// newer Gitaverse (it is never overwritten); `InvalidArgument` for a folder path that is
    /// not absolute or not a folder, and when `.gitaverse` or the file is a symbolic link that
    /// leads outside the folder (`architecture.outsideFolder`); `NotFound` for a folder that
    /// does not exist; `Cancelled`; the file system's errors.
    pub async fn write_saved(
        &self,
        root: &str,
        document: &ArchDocument,
        opts: &CallOptions,
    ) -> Result<()> {
        let fs = self.deps.fs.as_ref();
        let root = check_root(fs, root, opts).await?;
        let json = document.to_json()?;
        if let Some(text) = self.read_text(&root, SAVED_PATH, opts).await? {
            if text == json {
                tracing::debug!(
                    path = SAVED_PATH,
                    "architecture: the saved file is unchanged"
                );
                return Ok(());
            }
            if let Err(e) = ArchDocument::from_json(&text)
                && e.code() == ErrorCode::Unsupported
            {
                return Err(e);
            }
        }
        self.write_inside(&root, &[(SAVED_PATH, json.as_bytes())], opts)
            .await?;
        tracing::debug!(path = SAVED_PATH, "architecture: saved");
        Ok(())
    }

    /// Writes each `(rel, bytes)` below `root`: every target is checked first, then every
    /// parent folder is created and checked again, then the files are written; a refusal writes
    /// nothing.
    async fn write_inside(
        &self,
        root: &Root,
        files: &[(&str, &[u8])],
        opts: &CallOptions,
    ) -> Result<()> {
        let fs = self.deps.fs.as_ref();
        for (rel, _) in files {
            ensure_inside(fs, root, rel, opts).await?;
        }
        for (rel, _) in files {
            opts.cancel.check()?;
            let path = root.join(rel);
            if let Some(parent) = path.parent() {
                fs.mkdirp(parent, opts).await?;
            }
            ensure_inside(fs, root, rel, opts).await?;
        }
        for (rel, bytes) in files {
            opts.cancel.check()?;
            fs.write_file_atomic(&root.join(rel), bytes, opts).await?;
        }
        Ok(())
    }

    /// The files an export of `model` into the folder at `root` would write, with the text.
    /// Nothing is written.
    ///
    /// `recommended` is the target the README's size (or the saved document's preferences, when
    /// the saved file is readable) recommends; `request.choice` `None` takes it. With
    /// `request.changes` the document starts with the section "What changed since …": the
    /// baseline is compared with `model` (`changes`, where a flow found by Claude is never new,
    /// changed or removed, and `with_removed` to draw what was removed).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a target outside the folder or behind a symbolic link
    /// (`architecture.outsideFolder`), a custom path that is not a Markdown path inside the
    /// folder, a file whose markers are unbalanced, a diagram the export's lint refuses, the
    /// label of a baseline that is not one line of 1 to 80 characters
    /// (`architecture.export.since`), and a folder path that is not absolute or not a folder; `NotFound` for a folder that does not
    /// exist; `Cancelled`; the file system's errors.
    pub async fn export_preview(
        &self,
        root: &str,
        model: &ArchModel,
        request: &ExportRequest,
        opts: &CallOptions,
    ) -> Result<ExportPlan> {
        let root = check_root(self.deps.fs.as_ref(), root, opts).await?;
        Ok(self.plan_export_at(&root, model, request, opts).await?.plan)
    }

    async fn plan_export_at(
        &self,
        root: &Root,
        model: &ArchModel,
        request: &ExportRequest,
        opts: &CallOptions,
    ) -> Result<Planned> {
        if let Some(changes) = &request.changes {
            check_since(&changes.since)?;
        }
        let prefs = match self.read_saved_at(root, opts).await {
            Ok(Some(document)) => sane_prefs(&document.export),
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Ok(None) | Err(_) => ExportPrefs::default(),
        };
        let readme = self.read_text(root, README, opts).await?;
        let recommended = recommended(readme.as_deref(), &prefs);
        let choice = request
            .choice
            .clone()
            .unwrap_or_else(|| recommended.clone());
        let target = target_of(&choice)?;
        let (doc_path, doc_dir) = document_of(&target);
        let mut existing: BTreeMap<String, Option<String>> = BTreeMap::new();
        if doc_path != README {
            let text = self.read_text(root, doc_path, opts).await?;
            existing.insert(doc_path.to_owned(), text);
        }
        existing.insert(README.to_owned(), readme.clone());
        opts.cancel.check()?;
        let compared = request.changes.as_ref().map(|c| {
            let d = crate::model::changes(&c.base, model);
            let merged = with_removed(&c.base, model, &d);
            (c.since.as_str(), d, merged)
        });
        let changes = compared.as_ref().map(|(since, diff, merged)| Changes {
            since,
            diff,
            merged,
        });
        let writes = plan_export(
            model,
            &request.sections,
            &target,
            &existing,
            changes.as_ref(),
        )?;
        let preview = render(model, &request.sections, doc_dir, changes.as_ref());
        let plan = ExportPlan {
            files: writes.iter().map(file_of).collect(),
            preview,
            recommended,
            readme_lines: readme.as_deref().map(line_count),
        };
        Ok(Planned { writes, plan })
    }

    /// Writes the export of `model` into the folder at `root`; answers the repository-relative
    /// paths written (a file the export would not change is not written).
    ///
    /// # Errors
    ///
    /// `Internal` (`architecture.export.lint`) when a document about to be written holds a
    /// diagram that would not render (nothing is written then); otherwise as
    /// [`export_preview`](Self::export_preview).
    pub async fn export_write(
        &self,
        root: &str,
        model: &ArchModel,
        request: &ExportRequest,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        let root = check_root(self.deps.fs.as_ref(), root, opts).await?;
        let Planned { writes, .. } = self.plan_export_at(&root, model, request, opts).await?;
        check_documents(&writes)?;
        let changed: Vec<(&str, &[u8])> = writes
            .iter()
            .filter(|w| w.change != FileChange::Unchanged)
            .map(|w| (w.path.as_str(), w.after.as_bytes()))
            .collect();
        self.write_inside(&root, &changed, opts).await?;
        let written: Vec<String> = changed.iter().map(|(p, _)| (*p).to_owned()).collect();
        tracing::debug!(files = written.len(), "architecture: exported");
        Ok(written)
    }

    /// The `lines` lines from line `start` (1-based) of the file at the repository-relative
    /// `path` in the folder at `root`, with 3 lines of context on each side, each cut at 400
    /// characters; the values of an `.env` file (or of a file the credential rules name) masked.
    /// The cited range is clamped to the file.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a path that is not relative or holds `..`, a path outside the
    /// folder or behind a symbolic link (`architecture.outsideFolder`), a file larger than
    /// 2 MiB or binary, something that is not a file, and a folder path that is not absolute or
    /// not a folder; `NotFound` for a missing file or folder; `Cancelled`; the file system's
    /// errors.
    pub async fn excerpt(
        &self,
        root: &str,
        path: &str,
        start: u32,
        lines: u32,
        opts: &CallOptions,
    ) -> Result<Excerpt> {
        check_relative(path)?;
        let fs = self.deps.fs.as_ref();
        let root = check_root(fs, root, opts).await?;
        ensure_inside(fs, &root, path, opts).await?;
        let native = root.join(path);
        let Some(stat) = fs.stat(&native, opts).await? else {
            return Err(AppError::new(
                ErrorCode::NotFound,
                Message::new("architecture.excerpt.missing", "{path} does not exist.")
                    .with_param("path", path.to_owned()),
            ));
        };
        if stat.kind != FileKind::File {
            return Err(invalid(
                "architecture.excerpt.notFile",
                "{path} is not a file.",
                path,
            ));
        }
        if stat.size > MAX_EXCERPT_BYTES {
            return Err(invalid(
                "architecture.excerpt.tooLarge",
                "{path} is too large to show.",
                path,
            ));
        }
        let bytes = fs.read_file(&native, opts).await?;
        if is_binary(&bytes) {
            return Err(invalid(
                "architecture.excerpt.binary",
                "{path} is a binary file.",
                path,
            ));
        }
        let text = String::from_utf8_lossy(&bytes);
        Ok(excerpt_of(path, &text, start, lines))
    }
}

/// Whole milliseconds of `d`, for the engine log.
fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The progress a reading that kept `files_kept` files reported, and the assembly that
/// followed: the files read every [`PROGRESS_EVERY`] files, then the files read when the reading
/// ended, then the assembly. A reused model reports it as its reading did.
fn report_kept(files_kept: u32, progress: &(dyn Fn(Progress) + Send + Sync)) {
    for n in 1..=files_kept / PROGRESS_EVERY {
        progress(Progress {
            phase: Phase::Reading,
            files: n * PROGRESS_EVERY,
        });
    }
    progress(Progress {
        phase: Phase::Reading,
        files: files_kept,
    });
    progress(Progress {
        phase: Phase::Assembling,
        files: files_kept,
    });
}

/// True when every planned file whose stat found it was last modified more than [`RACY_MS`]
/// before `stats_began` (the wall clock when the stats began). A file modified later, or dated
/// in the future, may change again without its stat changing, so the scan is not kept.
fn settled(seen: &[Seen], stats_began: Duration) -> bool {
    let began = i64::try_from(stats_began.as_millis()).unwrap_or(i64::MAX);
    let limit = began.saturating_sub(RACY_MS);
    seen.iter().all(|s| match s {
        Seen::Found(stat) => stat.mtime_ms < limit,
        Seen::Missing | Seen::Unreadable => true,
    })
}

/// The refusal of a repository that is not open.
pub(crate) fn not_open() -> AppError {
    AppError::new(
        ErrorCode::NotFound,
        Message::new("architecture.repoNotOpen", "The repository is not open."),
    )
}

/// An export's plan: the files with their texts, and the record the caller sees.
struct Planned {
    writes: Vec<FileWrite>,
    plan: ExportPlan,
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
