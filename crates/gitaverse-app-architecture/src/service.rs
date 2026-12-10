//! [`ArchitectureService`]: discovery of a folder, the saved model, the export and excerpts.

use std::sync::Arc;

use gitaverse_app_analysis::{BlockingPool, RepoResolver};
use gitaverse_app_settings::{SettingsReadOptions, SettingsService, setting};
use gitaverse_change_map::LayerMap;
use gitaverse_domain::RepoId;
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{ClockPort, DocumentStorePort, FileSystemPort};

use crate::model::{ArchDocument, ArchModel};
use crate::records::{Discovered, Excerpt, ExportPlan, ExportRequest, Progress};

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
    /// The app's documents (the cache of models).
    pub documents: Arc<dyn DocumentStorePort>,
    /// Timestamps.
    pub clock: Arc<dyn ClockPort>,
    /// Where discovery runs.
    pub pool: Arc<dyn BlockingPool>,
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
    deps: ArchitectureDeps,
}

impl std::fmt::Debug for ArchitectureService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ArchitectureService")
    }
}

#[expect(
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    reason = "the scaffold's bodies answer at once; the service's work awaits the ports"
)]
impl ArchitectureService {
    /// A service over `deps`.
    pub fn new(deps: ArchitectureDeps) -> Self {
        Self { deps }
    }

    /// Discovers the working folder at `root` (absolute). `repo` is the open repository at
    /// `root`, whose ignore rules the walk follows. `progress` hears each phase and the files
    /// listed or read. The model is returned as discovered, beside what is on disk at
    /// [`SAVED_PATH`].
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.notBuilt`) until the service is built; `Cancelled` when
    /// `opts` is cancelled; `NotFound` for a folder that does not exist; the file system's
    /// errors.
    pub async fn discover(
        &self,
        root: &str,
        repo: Option<&RepoId>,
        progress: &(dyn Fn(Progress) + Send + Sync),
        opts: &CallOptions,
    ) -> Result<Discovered> {
        let _ = (root, repo, progress, opts);
        Err(self.not_built())
    }

    /// The saved document of the folder at `root`; `None` when there is none.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.notBuilt`) until the service is built, and for a document
    /// written by a newer Gitaverse; `ParseError` for one that does not parse; `Cancelled`; the
    /// file system's errors.
    pub async fn read_saved(&self, root: &str, opts: &CallOptions) -> Result<Option<ArchDocument>> {
        let _ = (root, opts);
        Err(self.not_built())
    }

    /// Writes `document` to [`SAVED_PATH`] in the folder at `root`, atomically.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.notBuilt`) until the service is built, and when the file on
    /// disk was written by a newer Gitaverse (it is never overwritten); `Cancelled`; the file
    /// system's errors.
    pub async fn write_saved(
        &self,
        root: &str,
        document: &ArchDocument,
        opts: &CallOptions,
    ) -> Result<()> {
        let _ = (root, document, opts);
        Err(self.not_built())
    }

    /// The files an export of `model` into the folder at `root` would write, with the text.
    /// Nothing is written.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.notBuilt`) until the service is built; `InvalidArgument`
    /// for a target outside the folder or behind a symbolic link; `Cancelled`; the file
    /// system's errors.
    pub async fn export_preview(
        &self,
        root: &str,
        model: &ArchModel,
        request: &ExportRequest,
        opts: &CallOptions,
    ) -> Result<ExportPlan> {
        let _ = (root, model, request, opts);
        Err(self.not_built())
    }

    /// Writes the export of `model` into the folder at `root`; answers the repository-relative
    /// paths written.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.notBuilt`) until the service is built; `InvalidArgument`
    /// for a target outside the folder or behind a symbolic link, or a diagram the lint
    /// refuses (nothing is written then); `Cancelled`; the file system's errors.
    pub async fn export_write(
        &self,
        root: &str,
        model: &ArchModel,
        request: &ExportRequest,
        opts: &CallOptions,
    ) -> Result<Vec<String>> {
        let _ = (root, model, request, opts);
        Err(self.not_built())
    }

    /// The `lines` lines from line `start` (1-based) of the file at the repository-relative
    /// `path` in the folder at `root`, with some context; the values of an `.env` file masked.
    ///
    /// # Errors
    ///
    /// `Unsupported` (`architecture.notBuilt`) until the service is built; `InvalidArgument`
    /// for a path outside the folder or behind a symbolic link; `NotFound` for a missing file;
    /// `Cancelled`; the file system's errors.
    pub async fn excerpt(
        &self,
        root: &str,
        path: &str,
        start: u32,
        lines: u32,
        opts: &CallOptions,
    ) -> Result<Excerpt> {
        let _ = (root, path, start, lines, opts);
        Err(self.not_built())
    }

    /// The answer of a method that is not built yet.
    fn not_built(&self) -> AppError {
        let _ = &self.deps;
        AppError::new(
            ErrorCode::Unsupported,
            Message::new(
                "architecture.notBuilt",
                "Architecture is not available in this build yet.",
            ),
        )
    }
}
