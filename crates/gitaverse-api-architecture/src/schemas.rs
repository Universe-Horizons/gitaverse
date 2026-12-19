//! Parameters and event payloads of the `architecture` group. Results are the application's own
//! records (`Discovered`, `ExportPlan`, `Excerpt`, the saved `ArchDocument`, `DiscoveredAt`,
//! `Ages`, `RootSummary`, `Removals`), which serialise with camelCase names; the baselines, which the
//! service answers as pairs, are served as the plain records of
//! [`ArchitectureBaselineRevisions`].

use gitaverse_api::{Issues, Validate, check};
use gitaverse_application::analysis::Phase as RunPhase;
use gitaverse_application::architecture::model::{
    ArchDocument, ArchModel, ElementId, ExportSections,
};
use gitaverse_application::architecture::{
    Baselines, ExportChoice, MAX_SINCE_CHARS, Phase, RevInfo, RootSummary,
};
use serde::{Deserialize, Serialize};

/// The most folders of one `architecture.summary`.
pub const MAX_SUMMARY_ROOTS: usize = 64;

/// `architecture.discover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureDiscoverParams {
    /// The folder (an absolute path).
    pub root: String,
    /// The open repository at the folder, whose ignore rules the walk follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<String>,
    /// `true` reads every planned file again, as Refresh asks: the model kept for the folder is
    /// not answered, even when nothing it was made from changed. Absent or `false`: a folder
    /// whose files did not change answers its kept model without reading a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh: Option<bool>,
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
    /// The first section "What changed since …"; absent: no such section.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<ArchitectureExportChanges>,
}

/// The section "What changed since …" of an export (`changes` of
/// [`ArchitectureExportParams`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureExportChanges {
    /// The baseline's label as the heading prints it (a tag, or a commit id with its date): one
    /// line of 1 to 80 characters.
    pub since: String,
    /// The baseline's model, with the same corrections applied as the exported model.
    pub base: ArchModel,
}

impl Validate for ArchitectureExportParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("root", |i| check::path_string(i, &self.root));
        issues.field("choice", |i| {
            if let Some(ExportChoice::Other(path)) = &self.choice {
                check::repo_relative_path(i, path);
            }
        });
        check::optional(issues, "changes", self.changes.as_ref(), |i, c| {
            i.field("since", |i| since(i, &c.since));
        });
    }
}

/// The label of an export's baseline: one line (no control character, no line or paragraph
/// separator) of 1 to [`MAX_SINCE_CHARS`] characters.
fn since(issues: &mut Issues, s: &str) {
    let len = s.chars().count();
    check::refine(
        issues,
        (1..=MAX_SINCE_CHARS).contains(&len),
        "must be 1 to 80 characters",
    );
    check::refine(
        issues,
        !s.chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}'),
        "must be one line",
    );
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

/// `architecture.discoverAt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureDiscoverAtParams {
    /// The open repository.
    pub repo_id: String,
    /// The revision (a commit, a tag, `HEAD~10`, ...).
    pub rev: String,
}

impl Validate for ArchitectureDiscoverAtParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("rev", |i| check::revspec(i, &self.rev));
    }
}

/// The most element ids of one `architecture.removals`.
pub const MAX_REMOVAL_IDS: usize = 2_000;

/// `architecture.removals`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureRemovalsParams {
    /// The open repository.
    pub repo_id: String,
    /// The baseline's revision (a commit, a tag, `HEAD~10`, ...).
    pub base: String,
    /// The parts of the baseline to search, at most [`MAX_REMOVAL_IDS`].
    pub ids: Vec<ElementId>,
}

impl Validate for ArchitectureRemovalsParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("base", |i| check::revspec(i, &self.base));
        issues.field("ids", |i| {
            check::max_items(i, self.ids.len(), MAX_REMOVAL_IDS);
        });
    }
}

/// `architecture.baselines` and `architecture.ages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureRepoParams {
    /// The open repository.
    pub repo_id: String,
}

impl Validate for ArchitectureRepoParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
    }
}

/// `architecture.summary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureSummaryParams {
    /// The folders (absolute paths), 1 to [`MAX_SUMMARY_ROOTS`].
    pub roots: Vec<String>,
}

impl Validate for ArchitectureSummaryParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("roots", |i| {
            check::min_items(i, self.roots.len(), 1);
            check::max_items(i, self.roots.len(), MAX_SUMMARY_ROOTS);
            check::each(i, &self.roots, |i, root| check::path_string(i, root));
        });
    }
}

/// `architecture.summary` result: one summary per folder, in their order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureSummaries {
    /// The summaries.
    pub summaries: Vec<RootSummary>,
}

/// `architecture.excerptAt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureExcerptAtParams {
    /// The open repository.
    pub repo_id: String,
    /// The revision the file is read at.
    pub rev: String,
    /// The repository-relative path of the file.
    pub path: String,
    /// The first cited line (1-based).
    pub start: u32,
    /// How many lines are cited (1 to 400).
    pub lines: u32,
}

impl Validate for ArchitectureExcerptAtParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("rev", |i| check::revspec(i, &self.rev));
        issues.field("path", |i| check::repo_relative_path(i, &self.path));
        issues.field("start", |i| check::at_least(i, self.start, 1));
        issues.field("lines", |i| check::between(i, self.lines, 1, 400));
    }
}

/// A commit some number of commits before HEAD (`HEAD~10`, `HEAD~50`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureCommitsAgo {
    /// How many commits before HEAD.
    pub commits: u32,
    /// The commit id.
    pub oid: String,
    /// Its author time, in Unix seconds.
    pub time: i64,
    /// The first line of its message.
    pub summary: String,
}

/// The newest commit at or before HEAD's date minus some days.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureDaysAgo {
    /// How many days before HEAD's date.
    pub days: u32,
    /// The commit id.
    pub oid: String,
    /// Its author time, in Unix seconds.
    pub time: i64,
    /// The first line of its message.
    pub summary: String,
}

/// A tag and the commit it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureTag {
    /// The tag's short name.
    pub name: String,
    /// The commit id.
    pub oid: String,
    /// Its author time, in Unix seconds.
    pub time: i64,
    /// The first line of its message.
    pub summary: String,
}

/// `architecture.baselines` result: the revisions the Since control offers, as plain records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureBaselineRevisions {
    /// HEAD; `null` in a repository without a commit.
    pub head: Option<RevInfo>,
    /// `HEAD~10` and `HEAD~50`, those that exist.
    pub commits_ago: Vec<ArchitectureCommitsAgo>,
    /// The newest commit at or before HEAD's date minus 7, 30 and 90 days, those that exist.
    pub days_ago: Vec<ArchitectureDaysAgo>,
    /// The five newest tags by their commit's date.
    pub tags: Vec<ArchitectureTag>,
}

impl From<Baselines> for ArchitectureBaselineRevisions {
    fn from(b: Baselines) -> Self {
        Self {
            head: b.head,
            commits_ago: b
                .commits_ago
                .into_iter()
                .map(|(commits, r)| ArchitectureCommitsAgo {
                    commits,
                    oid: r.oid,
                    time: r.time,
                    summary: r.summary,
                })
                .collect(),
            days_ago: b
                .days_ago
                .into_iter()
                .map(|(days, r)| ArchitectureDaysAgo {
                    days,
                    oid: r.oid,
                    time: r.time,
                    summary: r.summary,
                })
                .collect(),
            tags: b
                .tags
                .into_iter()
                .map(|(name, r)| ArchitectureTag {
                    name,
                    oid: r.oid,
                    time: r.time,
                    summary: r.summary,
                })
                .collect(),
        }
    }
}

/// The most paths of the `excluded` list of `architecture.flows.prepare`.
pub const MAX_FLOWS_EXCLUDED: usize = 10_000;

/// `architecture.flows.prepare`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureFlowsPrepareParams {
    /// The open repository (a git repository: only git says which files are ignored).
    pub repo_id: String,
    /// The model whose catalogue and evidence the flows are found from.
    pub model: ArchModel,
    /// Source files whose default inclusion the user flipped.
    #[serde(default)]
    pub excluded: Vec<String>,
}

impl Validate for ArchitectureFlowsPrepareParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("excluded", |i| {
            check::max_items(i, self.excluded.len(), MAX_FLOWS_EXCLUDED);
            check::each(i, &self.excluded, |i, p| check::repo_relative_path(i, p));
        });
    }
}

/// The id of a prepared plan: 1 to 64 hexadecimal characters.
fn plan_id(issues: &mut Issues, id: &str) {
    check::len_between(issues, id, 1, 64);
    check::refine(
        issues,
        id.chars().all(|c| c.is_ascii_hexdigit()),
        "a plan id is hexadecimal",
    );
}

/// `architecture.flows.preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureFlowsPreviewParams {
    /// The prepared plan.
    pub plan_id: String,
}

impl Validate for ArchitectureFlowsPreviewParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("planId", |i| plan_id(i, &self.plan_id));
    }
}

/// `architecture.flows.preview` result: the exact prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureFlowsPreviewResult {
    /// The prompt text, as it will be sent.
    pub text: String,
}

/// `architecture.flows.run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureFlowsRunParams {
    /// The prepared plan.
    pub plan_id: String,
    /// The user confirmed what will be sent.
    #[serde(default)]
    pub accept_consent: bool,
}

impl Validate for ArchitectureFlowsRunParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("planId", |i| plan_id(i, &self.plan_id));
    }
}

/// `architecture.flows.cached`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureFlowsCachedParams {
    /// The open repository.
    pub repo_id: String,
    /// The current model, which the stored flows are checked against.
    pub model: ArchModel,
}

impl Validate for ArchitectureFlowsCachedParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
    }
}

/// `architecture.flows.progress`: the phase a flows run reached. The phase is the analysis
/// run's (`gitaverse_application::analysis::Phase`), not discovery's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureFlowsProgressPayload {
    /// The plan being run.
    pub plan_id: String,
    /// The phase reached.
    pub phase: RunPhase,
}
