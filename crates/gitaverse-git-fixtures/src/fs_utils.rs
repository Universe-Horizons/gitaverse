//! Removal of temporary directories (port of `fs-utils.ts`).

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::time::Duration;

use gitaverse_kernel::Result;

use crate::error::io_error;

pub use gitaverse_test_support::git_env::keep_temporary_files;

/// Options of [`remove_with_retry_using`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoveOptions {
    /// Maximum number of attempts, the first one included (at least one is always made).
    /// Default 8.
    pub attempts: u32,
    /// Delay before the second attempt; doubles on every retry up to one second. Default 25 ms.
    pub delay: Duration,
}

impl Default for RemoveOptions {
    fn default() -> Self {
        Self {
            attempts: 8,
            delay: Duration::from_millis(25),
        }
    }
}

const MAX_DELAY: Duration = Duration::from_secs(1);

/// Error kinds that mean "a handle is still open"; common on Windows (antivirus, indexers,
/// watchers). TypeScript lists `EBUSY`, `EPERM`, `ENOTEMPTY` and `EACCES`; Rust maps both
/// `EPERM` and `EACCES` to [`io::ErrorKind::PermissionDenied`].
fn is_retryable(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::ResourceBusy
            | io::ErrorKind::PermissionDenied
            | io::ErrorKind::DirectoryNotEmpty
    )
}

/// Removes a file or a directory tree; a missing path is not an error (`rm -rf`).
///
/// # Errors
///
/// The first I/O error other than "not found".
pub fn remove_tree(path: &Path) -> io::Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) => Err(e),
    };
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Removes a directory tree, retrying on busy, permission and not-empty errors with exponential
/// back-off (default [`RemoveOptions`]). Missing paths are not an error.
///
/// # Errors
///
/// [`ErrorCode::Io`](gitaverse_kernel::ErrorCode::Io) with the last error (its kind in the
/// `ioKind` detail) once the attempts are used up, or at once for any other error.
pub fn remove_with_retry(path: &Path) -> Result<()> {
    remove_with_retry_using(
        path,
        RemoveOptions::default(),
        remove_tree,
        std::thread::sleep,
    )
}

/// [`remove_with_retry`] with explicit options and replaceable removal and sleep primitives, so
/// the retry loop is testable without a real locked file.
///
/// # Errors
///
/// As [`remove_with_retry`].
pub fn remove_with_retry_using(
    path: &Path,
    options: RemoveOptions,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
    mut sleep: impl FnMut(Duration),
) -> Result<()> {
    let attempts = options.attempts.max(1);
    let mut delay = options.delay;
    let mut attempt = 1;
    loop {
        match remove(path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if attempt >= attempts || !is_retryable(e.kind()) {
                    return Err(io_error("remove", path, &e));
                }
                sleep(delay);
                delay = (delay * 2).min(MAX_DELAY);
                attempt += 1;
            }
        }
    }
}

/// True when `vars` has `GITAVERSE_TEST_KEEP_TMP=1` (the TypeScript `keepTemporaryFiles(parent)`);
/// [`keep_temporary_files`] reads the process environment.
pub fn keep_temporary_files_in(vars: &BTreeMap<String, String>) -> bool {
    vars.get("GITAVERSE_TEST_KEEP_TMP")
        .is_some_and(|v| v == "1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_kernel::ErrorCode;

    fn kind_error(kind: io::ErrorKind) -> io::Error {
        io::Error::from(kind)
    }

    fn io_kind(e: &gitaverse_kernel::AppError) -> Option<String> {
        e.details()
            .get("ioKind")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    }

    #[test]
    fn retries_ebusy_and_succeeds_once_the_handle_is_released() {
        let mut calls = 0;
        let mut sleeps = 0;
        remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions::default(),
            |_| {
                calls += 1;
                if calls < 3 {
                    Err(kind_error(io::ErrorKind::ResourceBusy))
                } else {
                    Ok(())
                }
            },
            |_| sleeps += 1,
        )
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(sleeps, 2);
    }

    #[test]
    fn backs_off_exponentially_and_caps_the_delay_at_one_second() {
        let mut delays = Vec::new();
        let e = remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions {
                attempts: 8,
                delay: Duration::from_millis(300),
            },
            |_| Err(kind_error(io::ErrorKind::ResourceBusy)),
            |d| delays.push(d.as_millis()),
        )
        .unwrap_err();
        assert_eq!(io_kind(&e).as_deref(), Some("ResourceBusy"));
        assert_eq!(delays, [300, 600, 1000, 1000, 1000, 1000, 1000]);
    }

    fn also_retries(kind: io::ErrorKind) {
        let mut calls = 0;
        remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions::default(),
            |_| {
                calls += 1;
                if calls == 1 {
                    Err(kind_error(kind))
                } else {
                    Ok(())
                }
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(calls, 2);
    }

    #[test]
    fn also_retries_eperm() {
        // EPERM and EACCES are both `PermissionDenied`; raw errno values are POSIX-only.
        also_retries(io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn also_retries_enotempty() {
        also_retries(io::ErrorKind::DirectoryNotEmpty);
    }

    #[test]
    fn also_retries_eacces() {
        also_retries(io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn gives_up_after_the_configured_attempts_and_rethrows_the_last_error() {
        let mut calls = 0;
        let e = remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions {
                attempts: 3,
                ..RemoveOptions::default()
            },
            |_| {
                calls += 1;
                Err(kind_error(io::ErrorKind::ResourceBusy))
            },
            |_| {},
        )
        .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Io);
        assert_eq!(io_kind(&e).as_deref(), Some("ResourceBusy"));
        assert_eq!(calls, 3);
    }

    #[test]
    fn does_not_retry_unrelated_errors() {
        let mut calls = 0;
        // EIO; on Windows ERROR_IO_DEVICE (raw 5 is ERROR_ACCESS_DENIED there).
        let eio = if cfg!(windows) { 1117 } else { 5 };
        let e = remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions::default(),
            |_| {
                calls += 1;
                Err(io::Error::from_raw_os_error(eio))
            },
            |_| {},
        )
        .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Io);
        assert_eq!(calls, 1);
    }

    #[test]
    fn does_not_retry_errors_without_a_code() {
        let mut calls = 0;
        let e = remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions::default(),
            |_| {
                calls += 1;
                Err(io::Error::other("boom"))
            },
            |_| {},
        )
        .unwrap_err();
        assert!(e.to_string().contains("boom"));
        assert_eq!(calls, 1);
    }

    #[test]
    fn attempts_at_least_once_even_with_attempts_0() {
        let mut calls = 0;
        remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions {
                attempts: 0,
                ..RemoveOptions::default()
            },
            |_| {
                calls += 1;
                Ok(())
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(calls, 1);
    }

    #[test]
    fn really_removes_a_directory_tree_and_tolerates_a_missing_path() {
        let dir = tempfile::Builder::new().prefix("fx-rm-").tempdir().unwrap();
        let path = dir.path().to_path_buf();
        std::fs::create_dir_all(path.join("sub")).unwrap();
        std::fs::write(path.join("f"), "x").unwrap();
        std::fs::write(path.join("sub/g"), "y").unwrap();
        remove_with_retry(&path).unwrap();
        assert!(!path.exists());
        remove_with_retry(&path).unwrap();
        // A plain file is removed too (`rm -rf` semantics).
        let file = tempfile::NamedTempFile::new().unwrap().into_temp_path();
        remove_with_retry(&file).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn uses_the_real_sleep_between_attempts_when_none_is_injected() {
        let mut calls = 0;
        remove_with_retry_using(
            Path::new("/x"),
            RemoveOptions {
                delay: Duration::from_millis(1),
                ..RemoveOptions::default()
            },
            |_| {
                calls += 1;
                if calls == 1 {
                    Err(kind_error(io::ErrorKind::ResourceBusy))
                } else {
                    Ok(())
                }
            },
            std::thread::sleep,
        )
        .unwrap();
        assert_eq!(calls, 2);
    }

    #[test]
    fn keep_temporary_files_is_true_only_for_gitaverse_test_keep_tmp_1() {
        let vars = |v: Option<&str>| -> BTreeMap<String, String> {
            v.map(|v| ("GITAVERSE_TEST_KEEP_TMP".to_owned(), v.to_owned()))
                .into_iter()
                .collect()
        };
        assert!(keep_temporary_files_in(&vars(Some("1"))));
        assert!(!keep_temporary_files_in(&vars(Some("0"))));
        assert!(!keep_temporary_files_in(&vars(None)));
    }
}
