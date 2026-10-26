//! Adapts the engine's [`FileSystemPort`] to the parsers' [`OperationStateFileSystem`] (the
//! parsers crate may not depend on ports; TypeScript passes the port structurally).

use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::{RepositoryInfo, RepositoryOperationState};
use gitaverse_git_parsers::{OperationStateFileSystem, OperationStateReader, StateFileKind};
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{FileKind, FileSystemPort};

/// The engine's [`FileSystemPort`] seen as the operation-state reader's file system (the
/// parsers crate may not depend on ports; TypeScript passes the port structurally). Shared with
/// `gitaverse-git-rewrite` through [`internal`](crate::internal).
#[derive(Clone)]
pub struct PortFs(pub Arc<dyn FileSystemPort>);

impl std::fmt::Debug for PortFs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PortFs").finish_non_exhaustive()
    }
}

impl OperationStateFileSystem for PortFs {
    fn read_text<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> impl Future<Output = Result<String>> + Send + 'a {
        self.0.read_text(path, opts)
    }

    async fn stat<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> Result<Option<StateFileKind>> {
        Ok(self.0.stat(path, opts).await?.map(|st| match st.kind {
            FileKind::File => StateFileKind::File,
            FileKind::Directory => StateFileKind::Directory,
            FileKind::Symlink | FileKind::Other => StateFileKind::Other,
        }))
    }
}

/// Reads the operation state of `repo` from its git directory.
pub(crate) async fn read_operation_state(
    fs: &Arc<dyn FileSystemPort>,
    repo: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<RepositoryOperationState> {
    OperationStateReader::new(PortFs(Arc::clone(fs)))
        .read(repo, opts)
        .await
}
