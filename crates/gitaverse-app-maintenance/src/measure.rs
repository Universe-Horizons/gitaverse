//! Size of a repository's object store, for before/after reporting (port of
//! `maintenance/measure.ts`).

use std::path::{Path, PathBuf};

use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{FileKind, FileSystemPort};

/// Directory entries visited at most; beyond it the size is not reported (huge stores).
pub(crate) const MAX_MEASURED_ENTRIES: usize = 200_000;

/// Total size in bytes of the files below `dir` (symbolic links are not followed). `Ok(None)`
/// when the directory is missing or unreadable, the walk exceeds [`MAX_MEASURED_ENTRIES`], or
/// `opts.cancel` is cancelled. Never `Err` (TS `AsyncResult<number | null>` that is always `Ok`).
///
/// # Errors
///
/// None: every failure is `Ok(None)`.
pub(crate) async fn directory_size(
    fs: &dyn FileSystemPort,
    dir: &Path,
    opts: &CallOptions,
) -> Result<Option<u64>> {
    let mut total: u64 = 0;
    let mut visited: usize = 0;
    let mut pending: Vec<PathBuf> = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        if opts.cancel.is_cancelled() {
            return Ok(None);
        }
        let Ok(entries) = fs.read_dir(&current, opts).await else {
            return Ok(None);
        };
        for e in entries {
            visited += 1;
            if visited > MAX_MEASURED_ENTRIES {
                return Ok(None);
            }
            let p = current.join(&e.name);
            match e.kind {
                FileKind::Directory => pending.push(p),
                FileKind::File => {
                    if let Ok(Some(st)) = fs.stat(&p, opts).await {
                        total = total.saturating_add(st.size);
                    }
                }
                FileKind::Symlink | FileKind::Other => {}
            }
        }
    }
    Ok(Some(total))
}
