//! What a folder holds, for a folder tab's home (Rust addition, F-028): the drawings of its
//! `.imagination/`, its top-level files and folders, whether it has a `.git` now and whether
//! it is the user's home folder. Read through the OS file system port, without the core (the
//! folder is no repository).

use std::path::Path;

use gitaverse_kernel::{AppError, CallOptions, ErrorCode};
use gitaverse_ports::{FileKind, FileSystemPort};
use gitaverse_ui_model::{BridgeError, BridgeResult, FolderSummary};

/// Imagination's folder at the root.
const IMAGINATION: &str = ".imagination";
/// A drawing's file.
const DRAWING: &str = "drawing.json";
/// The drawings a summary lists by name.
const RECENT: usize = 3;

fn fs_error(e: &AppError) -> BridgeError {
    BridgeError {
        code: e.code().as_str().to_owned(),
        message: e.to_string(),
    }
}

/// `path` without trailing separators (a root keeps its own).
fn trimmed(path: &str) -> &str {
    let t = path.trim_end_matches(['/', '\\']);
    if t.is_empty() { path } else { t }
}

/// The modification time of `dir/drawing.json`, when it is a file.
async fn drawing_time(fs: &dyn FileSystemPort, dir: &Path, o: &CallOptions) -> Option<i64> {
    match fs.stat(&dir.join(DRAWING), o).await {
        Ok(Some(st)) if st.kind == FileKind::File => Some(st.mtime_ms),
        _ => None,
    }
}

/// The sub-folder names of `dir` that do not start with a dot (none when it cannot be read).
async fn sub_folders(fs: &dyn FileSystemPort, dir: &Path, o: &CallOptions) -> Vec<String> {
    let Ok(entries) = fs.read_dir(dir, o).await else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .into_iter()
        .filter(|e| e.kind == FileKind::Directory)
        .filter_map(|e| e.name.into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort();
    names
}

/// The drawings under `root/.imagination` (a drawing folder, or an idea folder holding
/// drawing folders): their modification times and folder-relative `drawing.json` paths.
async fn drawings(fs: &dyn FileSystemPort, root: &Path, o: &CallOptions) -> Vec<(i64, String)> {
    let base = root.join(IMAGINATION);
    let mut found = Vec::new();
    for name in sub_folders(fs, &base, o).await {
        let dir = base.join(&name);
        if let Some(t) = drawing_time(fs, &dir, o).await {
            found.push((t, format!("{IMAGINATION}/{name}/{DRAWING}")));
            continue;
        }
        for inner in sub_folders(fs, &dir, o).await {
            if let Some(t) = drawing_time(fs, &dir.join(&inner), o).await {
                found.push((t, format!("{IMAGINATION}/{name}/{inner}/{DRAWING}")));
            }
        }
    }
    found
}

/// What the folder at `path` holds; `home` is the user's home folder, when known.
///
/// # Errors
///
/// `NotFound` when `path` does not exist, `NotADirectory` when it is not a folder, the file
/// system's error when it cannot be listed.
pub async fn folder_summary(
    fs: &dyn FileSystemPort,
    path: &str,
    home: Option<&str>,
    o: &CallOptions,
) -> BridgeResult<FolderSummary> {
    let root = Path::new(path);
    match fs.stat(root, o).await.map_err(|e| fs_error(&e))? {
        None => {
            return Err(BridgeError {
                code: ErrorCode::NotFound.as_str().to_owned(),
                message: format!("Path not found: {path}"),
            });
        }
        Some(st) if st.kind != FileKind::Directory => {
            return Err(BridgeError {
                code: "NotADirectory".to_owned(),
                message: format!("Not a folder: {path}"),
            });
        }
        Some(_) => {}
    }
    let entries = fs.read_dir(root, o).await.map_err(|e| fs_error(&e))?;
    let mut summary = FolderSummary {
        home: home.is_some_and(|h| trimmed(h) == trimmed(path)),
        ..FolderSummary::default()
    };
    for e in entries {
        match e.name.to_str() {
            Some(".git") => summary.has_git = true,
            Some(IMAGINATION) => {}
            _ if e.kind == FileKind::Directory => summary.folders += 1,
            _ => summary.files += 1,
        }
    }
    let mut found = drawings(fs, root, o).await;
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    summary.drawings = found.len();
    summary.last_edited_ms = found.first().map(|(t, _)| *t);
    summary.recent = found.into_iter().take(RECENT).map(|(_, p)| p).collect();
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::trimmed;

    #[test]
    fn trailing_separators_are_ignored_but_roots_kept() {
        assert_eq!(trimmed("/home/ana/"), "/home/ana");
        assert_eq!(trimmed("C:\\Users\\ana\\"), "C:\\Users\\ana");
        assert_eq!(trimmed("/"), "/");
    }
}
