//! Parameters, results and event payloads of the `analysis` group. Results are the application's
//! own records (`AnalysisPlan`, `AnalysisResult`, `KeyStatus`), which serialise with camelCase
//! names.

use std::collections::BTreeMap;

use gitaverse_api::{DiffSpecParam, Issues, Validate, check};
use gitaverse_application::analysis::{Mark, Phase};
use gitaverse_kernel::Secret;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// `analysis.prepare`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisPrepareParams {
    /// The repository.
    pub repo_id: String,
    /// A commit (first parent), `index` (staged) or `worktree` (unstaged).
    pub spec: DiffSpecParam,
    /// Paths whose default inclusion the user flipped.
    #[serde(default)]
    pub excluded: Vec<String>,
    /// The working-copy probe (index tree oid and status hash) for `analysis.cached.wip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<String>,
}

impl Validate for AnalysisPrepareParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.nested("spec", &self.spec);
        issues.field("excluded", |i| {
            check::max_items(i, self.excluded.len(), 10_000);
            check::each(i, &self.excluded, |i, p| check::repo_relative_path(i, p));
        });
        check::optional(issues, "probe", self.probe.as_ref(), |i, p| {
            check::len_between(i, p, 1, 200);
        });
    }
}

/// `analysis.preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisPlanParams {
    /// The prepared plan.
    pub plan_id: String,
}

fn plan_id(issues: &mut Issues, id: &str) {
    check::len_between(issues, id, 1, 64);
    check::refine(
        issues,
        id.chars().all(|c| c.is_ascii_hexdigit()),
        "a plan id is hexadecimal",
    );
}

impl Validate for AnalysisPlanParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("planId", |i| plan_id(i, &self.plan_id));
    }
}

/// `analysis.preview` result: the exact prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisPreviewResult {
    /// The prompt text, as it will be sent.
    pub text: String,
}

/// `analysis.run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisRunParams {
    /// The repository (scopes the progress events).
    pub repo_id: String,
    /// The prepared plan.
    pub plan_id: String,
    /// The user confirmed what will be sent.
    #[serde(default)]
    pub accept_consent: bool,
}

impl Validate for AnalysisRunParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("planId", |i| plan_id(i, &self.plan_id));
    }
}

/// `analysis.cached.commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisCachedCommitParams {
    /// The repository.
    pub repo_id: String,
    /// The commit.
    pub oid: String,
}

impl Validate for AnalysisCachedCommitParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("oid", |i| check::oid(i, &self.oid));
    }
}

/// `analysis.cached.wip`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisCachedWipParams {
    /// The repository.
    pub repo_id: String,
    /// `staged` or `unstaged`.
    pub area: String,
    /// The probe given to `analysis.prepare`.
    pub probe: String,
}

impl Validate for AnalysisCachedWipParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("area", |i| {
            check::refine(
                i,
                self.area == "staged" || self.area == "unstaged",
                "staged or unstaged",
            );
        });
        issues.field("probe", |i| check::len_between(i, &self.probe, 1, 200));
    }
}

/// An API key on its way in: deserialised straight into a [`Secret`], `Debug` prints `***`, and
/// a malformed value produces a fixed message that never repeats it.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKeyParam(pub Secret);

impl std::fmt::Debug for ApiKeyParam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl Serialize for ApiKeyParam {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // The client sends the key in the request it builds; nothing else serialises it.
        s.serialize_str(self.0.expose())
    }
}

impl<'de> Deserialize<'de> for ApiKeyParam {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(d) {
            Ok(serde_json::Value::String(s)) => Ok(Self(Secret::new(s))),
            _ => Err(serde::de::Error::custom("expected an API key string")),
        }
    }
}

/// `analysis.key.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisKeySetParams {
    /// The key.
    pub key: ApiKeyParam,
}

impl Validate for AnalysisKeySetParams {
    fn validate(&self, issues: &mut Issues) {
        let k = self.key.0.expose();
        issues.field("key", |i| {
            check::refine(
                i,
                !k.trim().is_empty() && k.len() <= 512,
                "an API key of 1 to 512 characters",
            );
        });
    }
}

/// `analysis.marks.set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisMarksSetParams {
    /// The repository.
    pub repo_id: String,
    /// The result.
    pub result_key: String,
    /// The claim.
    pub claim_id: String,
    /// The mark (`none` clears it).
    pub mark: Mark,
}

fn hex_id(issues: &mut Issues, s: &str, max: usize) {
    check::len_between(issues, s, 1, max);
    check::refine(
        issues,
        s.chars().all(|c| c.is_ascii_hexdigit()),
        "hexadecimal",
    );
}

impl Validate for AnalysisMarksSetParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("resultKey", |i| hex_id(i, &self.result_key, 64));
        issues.field("claimId", |i| hex_id(i, &self.claim_id, 64));
    }
}

/// `analysis.marks.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnalysisMarksGetParams {
    /// The repository.
    pub repo_id: String,
    /// The result.
    pub result_key: String,
}

impl Validate for AnalysisMarksGetParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("resultKey", |i| hex_id(i, &self.result_key, 64));
    }
}

/// `analysis.marks.get` result: claim id → mark.
pub type AnalysisMarks = BTreeMap<String, Mark>;

/// `analysis.cache.count` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisCacheCountResult {
    /// Cached results.
    pub count: u64,
}

/// `analysis.progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisProgressPayload {
    /// The repository.
    pub repo_id: String,
    /// The plan being run.
    pub plan_id: String,
    /// The phase reached.
    pub phase: Phase,
}

/// `analysis.cacheOffer`: analysis was turned off; the client may offer to clear the cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisCacheOfferPayload {
    /// The repository whose override turned it off, `None` for the global switch.
    pub repo_path: Option<String>,
}
