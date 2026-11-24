//! Folders without git and the "Initialize git repository" dialog (Rust addition, F-028).
//!
//! A folder that is not a git repository opens in a folder tab ([`TabKind::Folder`]): the
//! window shows its folder home ([`FolderSummary`]: drawings and files) instead of the git
//! controls, and Imagination works in it without a history. The dialog ([`Modal::Init`],
//! [`InitForm`]) turns the folder into a repository through the core's `init.create`
//! ([`GitBridge::init_repository`](crate::GitBridge::init_repository)); the folder tab then
//! becomes the repository's tab, at the same place in the tab strip.
//!
//! [`TabKind::Folder`]: crate::TabKind::Folder
//! [`Modal::Init`]: crate::Modal::Init

/// The init dialog's title (and accessible name).
pub const INIT_DIALOG_TITLE: &str = "Initialize git repository";
/// The dialog's default branch.
pub const DEFAULT_BRANCH: &str = "main";
/// The licence the dialog picks when the licence is turned on.
pub const DEFAULT_LICENCE: &str = "MIT";
/// The message of the first commit the dialog makes.
pub const FIRST_COMMIT_MESSAGE: &str = "Initial commit";
/// The prefix of a folder tab's id (`folder:<path>`).
pub const FOLDER_TAB_PREFIX: &str = "folder:";
/// The status text of a folder tab.
pub const NOT_A_REPOSITORY: &str = "Not a git repository";

/// The id of the folder tab of `path`.
pub fn folder_tab_id(path: &str) -> String {
    format!("{FOLDER_TAB_PREFIX}{path}")
}

/// The template catalogue of `init.templates`: the `.gitignore` sets and the licence ids,
/// sorted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InitTemplates {
    /// The `.gitignore` sets (`Node`, `Rust`, ...).
    pub gitignore: Vec<String>,
    /// The licence ids (`MIT`, `Apache-2.0`, ...).
    pub licences: Vec<String>,
}

/// What `init.create` is asked to do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InitRequest {
    /// The folder, an absolute path.
    pub path: String,
    /// The initial branch; `None` leaves git's default.
    pub initial_branch: Option<String>,
    /// The `.gitignore` sets, concatenated in this order; empty for no `.gitignore`.
    pub gitignore: Vec<String>,
    /// The licence id; `None` for no licence.
    pub licence: Option<String>,
    /// Write a `README.md` titled with the folder's name.
    pub readme: bool,
}

/// What `init.create` did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InitDone {
    /// The new repository's working tree.
    pub path: String,
    /// The template files written (`README.md`, `LICENSE`, `.gitignore`).
    pub created: Vec<String>,
    /// The template files that already existed and were left untouched.
    pub skipped: Vec<String>,
}

/// A field of the init dialog, where an error is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InitField {
    /// "Default branch".
    Branch,
    /// ".gitignore".
    Gitignore,
    /// "Add a licence" and its picker.
    Licence,
}

/// Why a repository was not initialised: a user-facing sentence and the field it belongs to
/// (`None`: shown above the buttons).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitError {
    /// The field, when the error belongs to one.
    pub field: Option<InitField>,
    /// The user-facing sentence.
    pub message: String,
}

impl InitError {
    /// An error of `field`.
    pub fn at(field: InitField, message: impl Into<String>) -> Self {
        Self {
            field: Some(field),
            message: message.into(),
        }
    }

    /// An error of no field.
    pub fn general(message: impl Into<String>) -> Self {
        Self {
            field: None,
            message: message.into(),
        }
    }
}

/// The "Initialize git repository" dialog's form ([`AppState::init`](crate::AppState::init)).
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the dialog's check boxes and its running flag, one field each"
)]
pub struct InitForm {
    /// "Folder": the path the repository is created in (read-only in the dialog).
    pub folder: String,
    /// "Default branch" as typed.
    pub branch: String,
    /// ".gitignore": the chosen sets, in the order chosen; empty for none.
    pub gitignore: Vec<String>,
    /// "Add a README.md".
    pub readme: bool,
    /// "Add a licence".
    pub licence: bool,
    /// The licence picked (used when [`licence`](Self::licence) is on).
    pub licence_id: String,
    /// "Make a first commit".
    pub first_commit: bool,
    /// The template catalogue; `None` until loaded.
    pub templates: Option<InitTemplates>,
    /// Why the catalogue could not be loaded (the pickers then offer nothing).
    pub templates_error: Option<String>,
    /// The repository is being created (the buttons are disabled).
    pub running: bool,
    /// Why the last attempt failed, or the client-side check's finding.
    pub error: Option<InitError>,
}

impl Default for InitForm {
    fn default() -> Self {
        Self::for_folder(String::new())
    }
}

impl InitForm {
    /// The dialog's defaults for `folder`: branch `main`, no `.gitignore`, a README, no licence
    /// (MIT when turned on), a first commit.
    pub fn for_folder(folder: impl Into<String>) -> Self {
        Self {
            folder: folder.into(),
            branch: DEFAULT_BRANCH.to_owned(),
            gitignore: Vec::new(),
            readme: true,
            licence: false,
            licence_id: DEFAULT_LICENCE.to_owned(),
            first_commit: true,
            templates: None,
            templates_error: None,
            running: false,
            error: None,
        }
    }

    /// The error shown at `field`, if any.
    pub fn error_at(&self, field: InitField) -> Option<&str> {
        self.error
            .as_ref()
            .filter(|e| e.field == Some(field))
            .map(|e| e.message.as_str())
    }

    /// The error of no field, if any.
    pub fn general_error(&self) -> Option<&str> {
        self.error
            .as_ref()
            .filter(|e| e.field.is_none())
            .map(|e| e.message.as_str())
    }

    /// The request of this form, after the client-side check.
    ///
    /// # Errors
    ///
    /// The check's finding: an invalid branch name, or a licence turned on without one picked.
    pub fn request(&self) -> Result<InitRequest, InitError> {
        let branch = self.branch.trim();
        if let Some(why) = check_branch_name(branch) {
            return Err(InitError::at(InitField::Branch, why));
        }
        let licence = self.licence_id.trim();
        if self.licence && licence.is_empty() {
            return Err(InitError::at(InitField::Licence, "Pick a licence."));
        }
        Ok(InitRequest {
            path: self.folder.clone(),
            initial_branch: Some(branch.to_owned()),
            gitignore: self.gitignore.clone(),
            licence: self.licence.then(|| licence.to_owned()),
            readme: self.readme,
        })
    }
}

/// Why `name` is not a branch name git accepts (a subset of `git check-ref-format` rules), or
/// `None` when it is fine.
pub fn check_branch_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("Enter a branch name.");
    }
    if name.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return Some("A branch name cannot contain spaces or any of ~ ^ : ? * [ \\.");
    }
    if name.contains("..") || name.contains("@{") || name.contains("//") || name == "@" {
        return Some("This is not a valid branch name.");
    }
    if name.starts_with(['-', '/', '.']) || name.ends_with(['/', '.'])
        // git compares `.lock` case-sensitively.
        || name.strip_suffix(".lock").is_some()
    {
        return Some("This is not a valid branch name.");
    }
    if name.split('/').any(|part| part.starts_with('.')) {
        return Some("A part of a branch name cannot start with a dot.");
    }
    None
}

/// Whether `path` is the root of a file system (`/`, `C:\`, `C:`), where opening the folder
/// asks first.
pub fn is_filesystem_root(path: &str) -> bool {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return !path.is_empty();
    }
    let mut chars = trimmed.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(d), Some(':'), None) if d.is_ascii_alphabetic()
    )
}

/// What a folder holds, for its folder home: the drawings of its `.imagination/` and the files
/// and folders at its top level.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderSummary {
    /// Files at the top level (not counting `.git` and `.imagination`).
    pub files: usize,
    /// Folders at the top level (not counting `.git` and `.imagination`).
    pub folders: usize,
    /// Drawings in `.imagination/` (ideas' drawings included).
    pub drawings: usize,
    /// When a drawing was last saved (the newest `drawing.json`), in milliseconds since the
    /// Unix epoch; `None` without drawings.
    pub last_edited_ms: Option<i64>,
    /// Up to three drawings, newest first, as folder-relative `drawing.json` paths
    /// (`.imagination/<drawing>/drawing.json`; its `preview.png` is beside it).
    pub recent: Vec<String>,
    /// The folder has a `.git` now (it became a repository since it was opened).
    pub has_git: bool,
    /// The folder is the user's home folder.
    pub home: bool,
}

/// What a folder tab's home shows ([`AppState::folder_homes`](crate::AppState::folder_homes),
/// by path).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderHome {
    /// The summary; `None` while it loads, or when it could not be read.
    pub summary: Option<FolderSummary>,
    /// Why it could not be read.
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names_follow_git_rules() {
        for ok in ["main", "trunk", "feature/one", "v1.2", "a-b_c"] {
            assert_eq!(check_branch_name(ok), None, "{ok}");
        }
        for bad in [
            "",
            "has space",
            "a..b",
            "-x",
            "/x",
            "x/",
            "x.",
            "x.lock",
            "a//b",
            "@",
            "a@{b",
            "a~b",
            "a^b",
            "a:b",
            "a?b",
            "a*b",
            "a[b",
            "a\\b",
            "a/.b",
            ".x",
        ] {
            assert!(check_branch_name(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn roots_are_recognised() {
        for root in ["/", "C:\\", "C:", "c:/", "//"] {
            assert!(is_filesystem_root(root), "{root}");
        }
        for not in ["", "/home", "/home/ana/", "C:\\Users", "CD:"] {
            assert!(!is_filesystem_root(not), "{not}");
        }
    }

    #[test]
    fn a_form_checks_the_branch_and_the_licence() {
        let mut f = InitForm::for_folder("/p/art");
        let r = f.request().unwrap();
        assert_eq!(r.initial_branch.as_deref(), Some("main"));
        assert_eq!(r.licence, None);
        assert!(r.readme);
        f.branch = "bad name".to_owned();
        assert_eq!(f.request().unwrap_err().field, Some(InitField::Branch));
        f.branch = " trunk ".to_owned();
        f.licence = true;
        f.licence_id = String::new();
        assert_eq!(f.request().unwrap_err().field, Some(InitField::Licence));
        f.licence_id = "MIT".to_owned();
        let r = f.request().unwrap();
        assert_eq!(r.initial_branch.as_deref(), Some("trunk"));
        assert_eq!(r.licence.as_deref(), Some("MIT"));
    }
}
