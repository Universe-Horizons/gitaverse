//! Parameters and event payloads of the `architecture` group. Results are the application's own
//! records (`Discovered`, `ExportPlan`, `Excerpt`, the saved `ArchDocument`), which serialise with
//! camelCase names.

use gitaverse_api::{Issues, Validate, check};
use gitaverse_application::architecture::model::{ArchDocument, ArchModel, ExportSections};
use gitaverse_application::architecture::{ExportChoice, Phase};
use serde::{Deserialize, Serialize};

/// `architecture.discover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureDiscoverParams {
    /// The folder (an absolute path).
    pub root: String,
    /// The open repository at the folder, whose ignore rules the walk follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
}

impl Validate for ArchitectureDiscoverParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("root", |i| check::path_string(i, &self.root));
        check::optional(issues, "repoId", self.repo_id.as_ref(), |i, id| {
            check::repo_id(i, id);
        });
    }
}

/// `architecture.saved.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureRootParams {
    /// The folder (an absolute path).
    pub root: String,
}

impl Validate for ArchitectureRootParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("root", |i| check::path_string(i, &self.root));
    }
}

/// `architecture.saved.write`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureSavedWriteParams {
    /// The folder (an absolute path).
    pub root: String,
    /// The document to save at `.gitaverse/architecture.json`.
    pub document: ArchDocument,
}

impl Validate for ArchitectureSavedWriteParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("root", |i| check::path_string(i, &self.root));
    }
}

/// `architecture.export.preview` and `architecture.export.write`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureExportParams {
    /// The folder (an absolute path).
    pub root: String,
    /// The model to export.
    pub model: ArchModel,
    /// Where the export goes; absent lets the README's size decide.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<ExportChoice>,
    /// The sections.
    pub sections: ExportSections,
}

impl Validate for ArchitectureExportParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("root", |i| check::path_string(i, &self.root));
        issues.field("choice", |i| {
            if let Some(ExportChoice::Other(path)) = &self.choice {
                check::repo_relative_path(i, path);
            }
        });
    }
}

/// `architecture.export.write` result: the paths written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureExportWritten {
    /// The repository-relative paths written (a file the export would not change is not).
    pub written: Vec<String>,
}

/// `architecture.excerpt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureExcerptParams {
    /// The folder (an absolute path).
    pub root: String,
    /// The repository-relative path of the file.
    pub path: String,
    /// The first cited line (1-based).
    pub start: u32,
    /// How many lines are cited (1 to 400).
    pub lines: u32,
}

impl Validate for ArchitectureExcerptParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("root", |i| check::path_string(i, &self.root));
        issues.field("path", |i| check::repo_relative_path(i, &self.path));
        issues.field("start", |i| check::at_least(i, self.start, 1));
        issues.field("lines", |i| check::between(i, self.lines, 1, 400));
    }
}

/// `architecture.progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureProgressPayload {
    /// The folder being discovered.
    pub root: String,
    /// The phase reached.
    pub phase: Phase,
    /// Files listed (while listing) or read (while reading) so far.
    pub files: u32,
}
