//! The `.imagination/` folder at a repository's root: the gallery's drawings and ideas.
//!
//! ```text
//! .imagination/
//!   <drawing>/drawing.json      the notebook: its pages, layers and strokes (crate::format)
//!   <drawing>/preview.png       thumbnail of the first page, 512 px on the long side
//!   <idea>/idea.json            marks an idea folder (and keeps it in git when empty)
//!   <idea>/<drawing>/...        drawings grouped in the idea
//! ```
//!
//! A folder's name is the drawing's (or idea's) name, so renaming is a folder rename that git
//! records as a pure rename. Folders whose name starts with `.` are ignored (temporary files).
//!
//! # Where the I/O lives
//!
//! Every file operation goes through the injected
//! [`ImaginationFs`](gitaverse_ui_model::imagination::ImaginationFs) (the view model's
//! contract, like its `GitBridge`): `gitaverse-desktop` passes `gitaverse-ui-repo`'s
//! `PortImaginationFs`, which runs on `gitaverse_ports::FileSystemPort` and the OS adapter
//! (atomic writes through a temporary sibling and a rename), and the demo repository and the
//! tests pass a [`MemoryImaginationFs`]. The operations are asynchronous: the view awaits them
//! in its tasks, never on the foreground thread.

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use gitaverse_ui_model::imagination::{
    FsError, FsErrorKind, ImaginationFs, MemoryImaginationFs,
};

use crate::format::{self, FormatError};
use crate::model::Notebook;

/// The folder at the repository root that holds Imagination's files.
pub const FOLDER: &str = ".imagination";
/// The vector data file of a drawing folder.
pub const DRAWING_FILE: &str = "drawing.json";
/// The thumbnail file of a drawing folder.
pub const PREVIEW_FILE: &str = "preview.png";
/// The marker file of an idea folder.
pub const IDEA_FILE: &str = "idea.json";
/// Longest drawing or idea name, in characters.
pub const MAX_NAME_CHARS: usize = 80;

/// Why a gallery operation failed. The messages are shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    /// A file operation failed.
    #[error("{action} {path}: {message}")]
    Io {
        /// What was being done (`Could not save`).
        action: &'static str,
        /// The path involved.
        path: String,
        /// The OS message.
        message: String,
    },
    /// `drawing.json` could not be read.
    #[error("{path}: {source}")]
    Format {
        /// The file.
        path: String,
        /// The reason.
        source: FormatError,
    },
    /// The name cannot be a folder name.
    #[error("{0}")]
    InvalidName(String),
    /// Another drawing or idea already has this name.
    #[error("“{0}” already exists")]
    Exists(String),
}

impl StorageError {
    fn io(action: &'static str, path: &Path, e: &FsError) -> Self {
        Self::Io {
            action,
            path: path.display().to_string(),
            message: e.message.clone(),
        }
    }
}

/// Checks that `name` can be a folder name on every desktop platform and returns it trimmed.
///
/// # Errors
///
/// [`StorageError::InvalidName`] with the reason.
pub fn validate_name(name: &str) -> Result<String, StorageError> {
    let name = name.trim();
    let invalid = |why: &str| Err(StorageError::InvalidName(why.to_owned()));
    if name.is_empty() {
        return invalid("A name is required");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return invalid("The name is too long");
    }
    if name.starts_with('.') {
        return invalid("A name cannot start with a dot");
    }
    if name.ends_with('.') {
        return invalid("A name cannot end with a dot");
    }
    if let Some(c) = name.chars().find(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return Err(StorageError::InvalidName(format!(
            "A name cannot contain {}",
            if c.is_control() {
                "control characters".to_owned()
            } else {
                format!("“{c}”")
            }
        )));
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return invalid("This name is reserved on Windows");
    }
    Ok(name.to_owned())
}

/// Where a drawing lives: loose in `.imagination/`, or in an idea folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DrawingRef {
    /// The idea folder, `None` for a loose drawing.
    pub idea: Option<String>,
    /// The drawing's name (its folder name).
    pub name: String,
}

impl DrawingRef {
    /// A loose drawing.
    pub fn loose(name: impl Into<String>) -> Self {
        Self {
            idea: None,
            name: name.into(),
        }
    }

    /// A drawing in `idea`.
    pub fn in_idea(idea: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            idea: Some(idea.into()),
            name: name.into(),
        }
    }

    /// The path relative to `.imagination/`.
    pub fn relative(&self) -> PathBuf {
        match &self.idea {
            Some(idea) => Path::new(idea).join(&self.name),
            None => PathBuf::from(&self.name),
        }
    }

    /// Its `drawing.json` relative to the repository root, with `/`
    /// (`.imagination/idea/name/drawing.json`): the path git knows it by.
    pub fn repo_path(&self) -> String {
        format!("{FOLDER}/{}/{DRAWING_FILE}", self.key())
    }

    /// The folder relative to the repository root, with `/` and a final `/` (a prefix of
    /// every file of the drawing).
    pub fn repo_dir(&self) -> String {
        format!("{FOLDER}/{}/", self.key())
    }

    /// The drawing whose `drawing.json` is the repository-relative `path` (the inverse of
    /// [`DrawingRef::repo_path`]); `None` for another path.
    pub fn from_repo_path(path: &str) -> Option<Self> {
        let rest = path
            .strip_prefix(FOLDER)?
            .strip_prefix('/')?
            .strip_suffix(DRAWING_FILE)?
            .strip_suffix('/')?;
        let parts: Vec<&str> = rest.split('/').collect();
        match parts.as_slice() {
            [name] if !name.is_empty() => Some(Self::loose(*name)),
            [idea, name] if !idea.is_empty() && !name.is_empty() => {
                Some(Self::in_idea(*idea, *name))
            }
            _ => None,
        }
    }

    /// A stable key (element ids, maps): `idea/name` or `name`.
    pub fn key(&self) -> String {
        match &self.idea {
            Some(idea) => format!("{idea}/{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// An idea folder and its drawings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Idea {
    /// The idea's name (its folder name).
    pub name: String,
    /// Its drawings, by name.
    pub drawings: Vec<DrawingRef>,
}

/// What `.imagination/` holds, sorted by name (case-insensitively, then exactly).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Catalog {
    /// Drawings outside any idea.
    pub drawings: Vec<DrawingRef>,
    /// The ideas.
    pub ideas: Vec<Idea>,
}

impl Catalog {
    /// Every drawing, loose ones first.
    pub fn all(&self) -> impl Iterator<Item = &DrawingRef> {
        self.drawings
            .iter()
            .chain(self.ideas.iter().flat_map(|i| i.drawings.iter()))
    }
}

fn name_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// The `.imagination/` folder of one repository.
#[derive(Clone)]
pub struct Library {
    root: PathBuf,
    fs: Arc<dyn ImaginationFs>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl Library {
    /// The library of the repository at `repo_root` over `fs`.
    pub fn new(repo_root: impl AsRef<Path>, fs: Arc<dyn ImaginationFs>) -> Self {
        Self {
            root: repo_root.as_ref().join(FOLDER),
            fs,
        }
    }

    /// The `.imagination/` folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder of a drawing.
    pub fn drawing_dir(&self, drawing: &DrawingRef) -> PathBuf {
        self.root.join(drawing.relative())
    }

    /// The thumbnail path of a drawing.
    pub fn preview_path(&self, drawing: &DrawingRef) -> PathBuf {
        self.drawing_dir(drawing).join(PREVIEW_FILE)
    }

    /// The file system the library reads and writes through.
    pub fn fs(&self) -> &Arc<dyn ImaginationFs> {
        &self.fs
    }

    async fn is_drawing_dir(&self, dir: &Path) -> bool {
        self.fs.exists(dir.join(DRAWING_FILE)).await
    }

    async fn list(&self, dir: &Path, action: &'static str) -> Result<Vec<String>, StorageError> {
        let mut names: Vec<String> = self
            .fs
            .list_dirs(dir.to_path_buf())
            .await
            .map_err(|e| StorageError::io(action, dir, &e))?
            .into_iter()
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort_by(|a, b| name_order(a, b));
        Ok(names)
    }

    /// Lists the drawings and ideas. A missing `.imagination/` is an empty catalog.
    ///
    /// # Errors
    ///
    /// [`StorageError::Io`] when a folder cannot be listed.
    pub async fn catalog(&self) -> Result<Catalog, StorageError> {
        const ACTION: &str = "Could not list";
        let mut catalog = Catalog::default();
        for name in self.list(&self.root, ACTION).await? {
            let dir = self.root.join(&name);
            if self.is_drawing_dir(&dir).await {
                catalog.drawings.push(DrawingRef::loose(name));
            } else {
                let mut drawings = Vec::new();
                for d in self.list(&dir, ACTION).await? {
                    if self.is_drawing_dir(&dir.join(&d)).await {
                        drawings.push(DrawingRef::in_idea(name.clone(), d));
                    }
                }
                catalog.ideas.push(Idea { name, drawings });
            }
        }
        Ok(catalog)
    }

    /// Whether `name` is taken in `parent` (case-insensitively, as on macOS and Windows).
    async fn taken(&self, parent: &Path, name: &str) -> Result<bool, StorageError> {
        let lower = name.to_lowercase();
        Ok(self
            .fs
            .list_dirs(parent.to_path_buf())
            .await
            .map_err(|e| StorageError::io("Could not list", parent, &e))?
            .iter()
            .any(|n| n.to_lowercase() == lower))
    }

    fn parent_of(&self, idea: Option<&str>) -> PathBuf {
        match idea {
            Some(idea) => self.root.join(idea),
            None => self.root.clone(),
        }
    }

    /// A name like `base`, `base 2`, `base 3`… that is free in `idea` (or at the top level).
    ///
    /// # Errors
    ///
    /// [`StorageError::Io`] when the folder cannot be listed.
    pub async fn free_name(&self, idea: Option<&str>, base: &str) -> Result<String, StorageError> {
        let parent = self.parent_of(idea);
        if !self.taken(&parent, base).await? {
            return Ok(base.to_owned());
        }
        for n in 2.. {
            let candidate = format!("{base} {n}");
            if !self.taken(&parent, &candidate).await? {
                return Ok(candidate);
            }
        }
        Ok(base.to_owned())
    }

    /// Creates a drawing folder holding `notebook` (no preview yet).
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidName`], [`StorageError::Exists`], [`StorageError::Io`].
    pub async fn create_drawing(
        &self,
        idea: Option<&str>,
        name: &str,
        notebook: &Notebook,
    ) -> Result<DrawingRef, StorageError> {
        let name = validate_name(name)?;
        let parent = self.parent_of(idea);
        if idea.is_some() && !self.fs.exists(parent.clone()).await {
            return Err(StorageError::Io {
                action: "Could not create",
                path: parent.display().to_string(),
                message: "the idea does not exist".to_owned(),
            });
        }
        if self.taken(&parent, &name).await? {
            return Err(StorageError::Exists(name));
        }
        let reference = DrawingRef {
            idea: idea.map(str::to_owned),
            name,
        };
        let dir = self.drawing_dir(&reference);
        self.fs
            .create_dir_all(dir.clone())
            .await
            .map_err(|e| StorageError::io("Could not create", &dir, &e))?;
        let path = dir.join(DRAWING_FILE);
        self.fs
            .write_atomic(path.clone(), format::to_json(notebook).into_bytes())
            .await
            .map_err(|e| StorageError::io("Could not save", &path, &e))?;
        Ok(reference)
    }

    /// Creates an idea folder.
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidName`], [`StorageError::Exists`], [`StorageError::Io`].
    pub async fn create_idea(&self, name: &str) -> Result<String, StorageError> {
        let name = validate_name(name)?;
        if self.taken(&self.root, &name).await? {
            return Err(StorageError::Exists(name));
        }
        let dir = self.root.join(&name);
        self.fs
            .create_dir_all(dir.clone())
            .await
            .map_err(|e| StorageError::io("Could not create", &dir, &e))?;
        let path = dir.join(IDEA_FILE);
        self.fs
            .write_atomic(path.clone(), format::idea_json().into_bytes())
            .await
            .map_err(|e| StorageError::io("Could not create", &path, &e))?;
        Ok(name)
    }

    /// Reads a drawing's notebook (normalized: at least one page, each with a layer; a
    /// version 1 file is one page).
    ///
    /// # Errors
    ///
    /// [`StorageError::Io`]; [`StorageError::Format`], including a newer format version.
    pub async fn load(&self, drawing: &DrawingRef) -> Result<Notebook, StorageError> {
        let path = self.drawing_dir(drawing).join(DRAWING_FILE);
        let bytes = self
            .fs
            .read(path.clone())
            .await
            .map_err(|e| StorageError::io("Could not open", &path, &e))?;
        let mut notebook = format::from_json(&bytes).map_err(|source| StorageError::Format {
            path: path.display().to_string(),
            source,
        })?;
        notebook.normalize();
        Ok(notebook)
    }

    /// Writes a drawing's `drawing.json` (and `preview.png` when given), each atomically.
    /// Refuses to replace a file of a newer format version.
    ///
    /// # Errors
    ///
    /// [`StorageError::Format`] with [`FormatError::UnsupportedVersion`], [`StorageError::Io`].
    pub async fn save(
        &self,
        drawing: &DrawingRef,
        json: Vec<u8>,
        preview_png: Option<Vec<u8>>,
    ) -> Result<(), StorageError> {
        let dir = self.drawing_dir(drawing);
        let path = dir.join(DRAWING_FILE);
        if let Ok(existing) = self.fs.read(path.clone()).await
            && let Err(FormatError::UnsupportedVersion(v)) = format::check_version(&existing)
        {
            return Err(StorageError::Format {
                path: path.display().to_string(),
                source: FormatError::UnsupportedVersion(v),
            });
        }
        self.fs
            .create_dir_all(dir.clone())
            .await
            .map_err(|e| StorageError::io("Could not save", &dir, &e))?;
        self.fs
            .write_atomic(path.clone(), json)
            .await
            .map_err(|e| StorageError::io("Could not save", &path, &e))?;
        if let Some(png) = preview_png {
            let preview = dir.join(PREVIEW_FILE);
            self.fs
                .write_atomic(preview.clone(), png)
                .await
                .map_err(|e| StorageError::io("Could not save", &preview, &e))?;
        }
        Ok(())
    }

    /// Writes a drawing's `preview.png` alone, atomically: the thumbnail made after its
    /// `drawing.json` was written ([`Library::save`]), so that file never waits on it.
    ///
    /// # Errors
    ///
    /// [`StorageError::Io`].
    pub async fn save_preview(
        &self,
        drawing: &DrawingRef,
        preview_png: Vec<u8>,
    ) -> Result<(), StorageError> {
        let path = self.preview_path(drawing);
        self.fs
            .write_atomic(path.clone(), preview_png)
            .await
            .map_err(|e| StorageError::io("Could not save", &path, &e))
    }

    /// The thumbnail bytes, `None` when there is none yet.
    pub async fn preview(&self, drawing: &DrawingRef) -> Option<Vec<u8>> {
        self.fs.read(self.preview_path(drawing)).await.ok()
    }

    /// Renames a drawing (its folder) and returns its new reference.
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidName`], [`StorageError::Exists`], [`StorageError::Io`].
    pub async fn rename_drawing(
        &self,
        drawing: &DrawingRef,
        new_name: &str,
    ) -> Result<DrawingRef, StorageError> {
        let name = validate_name(new_name)?;
        if name == drawing.name {
            return Ok(drawing.clone());
        }
        let parent = self.parent_of(drawing.idea.as_deref());
        // A change of case only is allowed (the folder itself matches case-insensitively).
        if name.to_lowercase() != drawing.name.to_lowercase() && self.taken(&parent, &name).await? {
            return Err(StorageError::Exists(name));
        }
        let to = DrawingRef {
            idea: drawing.idea.clone(),
            name,
        };
        self.move_dir(&self.drawing_dir(drawing), &self.drawing_dir(&to))
            .await?;
        Ok(to)
    }

    /// Moves a drawing into `idea` (`None`: out of any idea), keeping its name.
    ///
    /// # Errors
    ///
    /// [`StorageError::Exists`], [`StorageError::Io`].
    pub async fn move_drawing(
        &self,
        drawing: &DrawingRef,
        idea: Option<&str>,
    ) -> Result<DrawingRef, StorageError> {
        if drawing.idea.as_deref() == idea {
            return Ok(drawing.clone());
        }
        let parent = self.parent_of(idea);
        if self.taken(&parent, &drawing.name).await? {
            return Err(StorageError::Exists(drawing.name.clone()));
        }
        let to = DrawingRef {
            idea: idea.map(str::to_owned),
            name: drawing.name.clone(),
        };
        self.move_dir(&self.drawing_dir(drawing), &self.drawing_dir(&to))
            .await?;
        Ok(to)
    }

    /// Renames an idea folder.
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidName`], [`StorageError::Exists`], [`StorageError::Io`].
    pub async fn rename_idea(&self, idea: &str, new_name: &str) -> Result<String, StorageError> {
        let name = validate_name(new_name)?;
        if name == idea {
            return Ok(name);
        }
        if name.to_lowercase() != idea.to_lowercase() && self.taken(&self.root, &name).await? {
            return Err(StorageError::Exists(name));
        }
        self.move_dir(&self.root.join(idea), &self.root.join(&name))
            .await?;
        Ok(name)
    }

    async fn move_dir(&self, from: &Path, to: &Path) -> Result<(), StorageError> {
        self.fs
            .rename(from.to_path_buf(), to.to_path_buf())
            .await
            .map_err(|e| StorageError::io("Could not rename", from, &e))
    }

    /// Deletes a drawing folder.
    ///
    /// # Errors
    ///
    /// [`StorageError::Io`].
    pub async fn delete_drawing(&self, drawing: &DrawingRef) -> Result<(), StorageError> {
        let dir = self.drawing_dir(drawing);
        self.fs
            .remove_dir_all(dir.clone())
            .await
            .map_err(|e| StorageError::io("Could not delete", &dir, &e))
    }

    /// Deletes an idea folder with its drawings.
    ///
    /// # Errors
    ///
    /// [`StorageError::Io`].
    pub async fn delete_idea(&self, idea: &str) -> Result<(), StorageError> {
        let dir = self.root.join(idea);
        self.fs
            .remove_dir_all(dir.clone())
            .await
            .map_err(|e| StorageError::io("Could not delete", &dir, &e))
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    reason = "test data"
)]
mod tests {
    use futures_lite::future::block_on;

    use super::*;
    use crate::model::{BrushKind, Drawing, Group, GroupId, PageId, Rgb8, Stroke, StrokePoint};

    const REPO: &str = "/repo";

    fn lib() -> (MemoryImaginationFs, Library) {
        let fs = MemoryImaginationFs::new();
        let lib = Library::new(REPO, Arc::new(fs.clone()));
        (fs, lib)
    }

    fn drawing() -> Notebook {
        Notebook::from_drawing(one_page())
    }

    fn one_page() -> Drawing {
        let mut d = Drawing::new(320, 200);
        d.layers[0].strokes.push(Stroke {
            brush: BrushKind::Pencil,
            color: Rgb8::new(10, 20, 30),
            size: 3.0,
            opacity: 0.8,
            points: vec![
                StrokePoint::new(1.0, 2.0, 0.3),
                StrokePoint::new(5.25, 6.5, 0.7),
            ],
            fill: None,
            dynamics: None,
        });
        d
    }

    #[test]
    fn names_are_checked_for_every_platform() {
        assert_eq!(validate_name("  Moon base  ").unwrap(), "Moon base");
        for bad in [
            "",
            "  ",
            ".hidden",
            "trailing.",
            "a/b",
            "a\\b",
            "a:b",
            "nul",
            "COM3.txt",
            "a\u{7}b",
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(validate_name(&"x".repeat(MAX_NAME_CHARS + 1)).is_err());
        assert!(validate_name("COMET").is_ok());
        assert!(validate_name("Ideas 2026 — v2").is_ok());
    }

    #[test]
    fn a_missing_folder_is_an_empty_catalog() {
        let (_fs, lib) = lib();
        assert_eq!(block_on(lib.catalog()).unwrap(), Catalog::default());
    }

    #[test]
    fn storage_round_trip_and_save_is_byte_identical() {
        let (fs, lib) = lib();
        let d = drawing();
        let r = block_on(lib.create_drawing(None, "Sketch", &d)).unwrap();
        let path = lib.drawing_dir(&r).join(DRAWING_FILE);
        assert_eq!(path, Path::new("/repo/.imagination/Sketch/drawing.json"));
        let first = fs.file(&path).unwrap();
        let loaded = block_on(lib.load(&r)).unwrap();
        assert_eq!(loaded, d);
        block_on(lib.save(
            &r,
            format::to_json(&loaded).into_bytes(),
            Some(b"png".to_vec()),
        ))
        .unwrap();
        let second = fs.file(&path).unwrap();
        assert_eq!(first, second);
        let again = block_on(lib.load(&r)).unwrap();
        block_on(lib.save(&r, format::to_json(&again).into_bytes(), None)).unwrap();
        assert_eq!(fs.file(&path).unwrap(), first);
        assert_eq!(block_on(lib.preview(&r)).as_deref(), Some(&b"png"[..]));
        // The thumbnail alone, written after the drawing.
        block_on(lib.save_preview(&r, b"png 2".to_vec())).unwrap();
        assert_eq!(block_on(lib.preview(&r)).as_deref(), Some(&b"png 2"[..]));
        assert_eq!(fs.file(&path).unwrap(), first);
        assert_eq!(
            fs.files(),
            [
                PathBuf::from("/repo/.imagination/Sketch/drawing.json"),
                PathBuf::from("/repo/.imagination/Sketch/preview.png"),
            ]
        );
    }

    #[test]
    fn ideas_group_drawings() {
        let (fs, lib) = lib();
        let d = drawing();
        block_on(lib.create_drawing(None, "b loose", &d)).unwrap();
        block_on(lib.create_drawing(None, "A loose", &d)).unwrap();
        let idea = block_on(lib.create_idea("Rockets")).unwrap();
        block_on(lib.create_drawing(Some(&idea), "Engine", &d)).unwrap();
        block_on(lib.create_idea("Empty")).unwrap();
        // A stray hidden folder is ignored.
        block_on(fs.create_dir_all(lib.root().join(".tmp"))).unwrap();
        let c = block_on(lib.catalog()).unwrap();
        let loose: Vec<_> = c.drawings.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(loose, ["A loose", "b loose"]);
        assert_eq!(c.ideas.len(), 2);
        assert_eq!(c.ideas[0].name, "Empty");
        assert!(c.ideas[0].drawings.is_empty());
        assert_eq!(
            c.ideas[1].drawings,
            [DrawingRef::in_idea("Rockets", "Engine")]
        );
        assert_eq!(c.all().count(), 3);
        assert!(fs.file(&lib.root().join("Empty").join(IDEA_FILE)).is_some());
    }

    #[test]
    fn rename_move_and_delete() {
        let (_fs, lib) = lib();
        let d = drawing();
        let r = block_on(lib.create_drawing(None, "One", &d)).unwrap();
        block_on(lib.create_drawing(None, "Two", &d)).unwrap();
        assert_eq!(
            block_on(lib.rename_drawing(&r, "two")),
            Err(StorageError::Exists("two".to_owned()))
        );
        let r = block_on(lib.rename_drawing(&r, "Uno")).unwrap();
        assert_eq!(block_on(lib.load(&r)).unwrap(), d);
        let r = block_on(lib.rename_drawing(&r, "UNO")).unwrap();
        assert_eq!(r.name, "UNO");
        let idea = block_on(lib.create_idea("Idea")).unwrap();
        let r = block_on(lib.move_drawing(&r, Some(&idea))).unwrap();
        assert_eq!(r, DrawingRef::in_idea("Idea", "UNO"));
        assert_eq!(block_on(lib.load(&r)).unwrap(), d);
        let idea = block_on(lib.rename_idea(&idea, "Big idea")).unwrap();
        let r = DrawingRef::in_idea(idea.clone(), "UNO");
        assert_eq!(block_on(lib.load(&r)).unwrap(), d);
        let r = block_on(lib.move_drawing(&r, None)).unwrap();
        block_on(lib.delete_drawing(&r)).unwrap();
        block_on(lib.delete_idea(&idea)).unwrap();
        let c = block_on(lib.catalog()).unwrap();
        assert_eq!(c.drawings, [DrawingRef::loose("Two")]);
        assert!(c.ideas.is_empty());
    }

    #[test]
    fn free_names_count_up() {
        let (_fs, lib) = lib();
        let d = drawing();
        assert_eq!(block_on(lib.free_name(None, "Sketch")).unwrap(), "Sketch");
        block_on(lib.create_drawing(None, "Sketch", &d)).unwrap();
        block_on(lib.create_drawing(None, "Sketch 2", &d)).unwrap();
        assert_eq!(block_on(lib.free_name(None, "sketch")).unwrap(), "sketch 3");
    }

    #[test]
    fn newer_files_are_never_overwritten() {
        let (fs, lib) = lib();
        let r = block_on(lib.create_drawing(None, "Future", &drawing())).unwrap();
        let path = lib.drawing_dir(&r).join(DRAWING_FILE);
        let newer = String::from_utf8(fs.file(&path).unwrap())
            .unwrap()
            .replace("\"version\": 2", "\"version\": 7");
        fs.put(&path, newer.as_bytes());
        assert!(matches!(
            block_on(lib.load(&r)),
            Err(StorageError::Format {
                source: FormatError::UnsupportedVersion(7),
                ..
            })
        ));
        let err =
            block_on(lib.save(&r, format::to_json(&drawing()).into_bytes(), None)).unwrap_err();
        assert!(err.to_string().contains("newer"), "{err}");
        assert_eq!(fs.file(&path).unwrap(), newer.as_bytes());
    }

    #[test]
    fn multi_page_notebooks_are_created_loaded_and_saved() {
        let (fs, lib) = lib();
        let mut nb = drawing();
        let mut cover = nb.blank_page();
        cover.name = "Cover".into();
        cover.drawing.layers.push(crate::model::Layer::new("Ink"));
        cover
            .drawing
            .groups
            .push(Group::new(GroupId(1), "Sky", None));
        cover.drawing.layers[1].group = Some(GroupId(1));
        cover.drawing.layers[1].locked = true;
        nb.pages.insert(0, cover);
        let r = block_on(lib.create_drawing(None, "Book", &nb)).unwrap();
        let path = lib.drawing_dir(&r).join(DRAWING_FILE);
        let written = fs.file(&path).unwrap();
        let loaded = block_on(lib.load(&r)).unwrap();
        assert_eq!(loaded, nb);
        assert_eq!(loaded.pages[0].id, PageId(2));
        assert_eq!(loaded.pages[1].id, PageId(1));
        block_on(lib.save(&r, format::to_json(&loaded).into_bytes(), None)).unwrap();
        assert_eq!(fs.file(&path).unwrap(), written);
    }

    #[test]
    fn a_version_1_file_loads_as_one_page() {
        let (fs, lib) = lib();
        let r = block_on(lib.create_drawing(None, "Old", &drawing())).unwrap();
        let path = lib.drawing_dir(&r).join(DRAWING_FILE);
        let v1 = r##"{"format": "gitaverse-imagination-drawing", "version": 1, "width": 320, "height": 200, "background": "#ffffff", "layers": []}"##;
        fs.put(&path, v1.as_bytes());
        let nb = block_on(lib.load(&r)).unwrap();
        assert_eq!(nb.pages.len(), 1);
        assert_eq!(nb.pages[0].name, "Page 1");
        assert_eq!(
            nb.pages[0].drawing.layers.len(),
            1,
            "an empty page gets a layer"
        );
        assert_eq!((nb.width(), nb.height()), (320, 200));
    }

    #[test]
    fn file_errors_name_the_action_and_the_path() {
        let (_fs, lib) = lib();
        let err = block_on(lib.load(&DrawingRef::loose("Gone"))).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Could not open /repo/.imagination/Gone/drawing.json: \
             Path not found: /repo/.imagination/Gone/drawing.json"
        );
    }

    #[test]
    fn repository_paths_round_trip() {
        let loose = DrawingRef::loose("Moon base");
        assert_eq!(loose.repo_path(), ".imagination/Moon base/drawing.json");
        assert_eq!(loose.repo_dir(), ".imagination/Moon base/");
        let idea = DrawingRef::in_idea("Universe", "Lanes");
        assert_eq!(idea.repo_path(), ".imagination/Universe/Lanes/drawing.json");
        for r in [loose, idea] {
            assert_eq!(DrawingRef::from_repo_path(&r.repo_path()), Some(r));
        }
        for bad in [
            "src/drawing.json",
            ".imagination/drawing.json",
            ".imagination/a/b/c/drawing.json",
            ".imagination/a/preview.png",
        ] {
            assert_eq!(DrawingRef::from_repo_path(bad), None, "{bad}");
        }
    }
}
