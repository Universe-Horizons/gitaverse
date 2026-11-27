//! Imagination's file access ([`ImaginationFs`]) over `std::fs`, for `save`.
//!
//! The app passes `gitaverse-ui-repo`'s `PortImaginationFs` (the OS port); this tool has no
//! core, so it writes with the standard library, with the same contract: atomic writes through
//! a hidden temporary sibling and a rename. Every future is ready when it is returned.

use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use gitaverse_ui_imagination::storage::{FsError, FsErrorKind, ImaginationFs};

type Ready<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

fn ready<T: Send + 'static>(value: T) -> Ready<T> {
    Box::pin(std::future::ready(value))
}

fn error(path: &Path, e: &std::io::Error) -> FsError {
    let kind = if e.kind() == ErrorKind::NotFound {
        FsErrorKind::NotFound
    } else {
        FsErrorKind::Other
    };
    FsError::new(kind, format!("{}: {e}", path.display()))
}

/// [`ImaginationFs`] on the local file system.
#[derive(Debug, Clone, Copy, Default)]
pub struct StdFs;

impl ImaginationFs for StdFs {
    fn read(&self, path: PathBuf) -> Ready<Result<Vec<u8>, FsError>> {
        ready(std::fs::read(&path).map_err(|e| error(&path, &e)))
    }

    fn write_atomic(&self, path: PathBuf, bytes: Vec<u8>) -> Ready<Result<(), FsError>> {
        let result = (|| {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let temp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
            std::fs::write(&temp, &bytes).map_err(|e| error(&temp, &e))?;
            std::fs::rename(&temp, &path).map_err(|e| {
                let _ = std::fs::remove_file(&temp);
                error(&path, &e)
            })
        })();
        ready(result)
    }

    fn list_dirs(&self, path: PathBuf) -> Ready<Result<Vec<String>, FsError>> {
        let result = match std::fs::read_dir(&path) {
            Ok(entries) => Ok(entries
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(error(&path, &e)),
        };
        ready(result)
    }

    fn exists(&self, path: PathBuf) -> Ready<bool> {
        ready(path.exists())
    }

    fn create_dir_all(&self, path: PathBuf) -> Ready<Result<(), FsError>> {
        ready(std::fs::create_dir_all(&path).map_err(|e| error(&path, &e)))
    }

    fn rename(&self, from: PathBuf, to: PathBuf) -> Ready<Result<(), FsError>> {
        ready(std::fs::rename(&from, &to).map_err(|e| error(&from, &e)))
    }

    fn remove_dir_all(&self, path: PathBuf) -> Ready<Result<(), FsError>> {
        let result = match std::fs::remove_dir_all(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(error(&path, &e)),
            _ => Ok(()),
        };
        ready(result)
    }
}
