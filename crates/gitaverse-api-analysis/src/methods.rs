//! The method markers of the `analysis` group (rust-coding-standards.md §14.2).

use gitaverse_api::{EmptyParams, NoParams, api_method};
use gitaverse_application::analysis::{AnalysisPlan, AnalysisResult, KeyStatus};
use gitaverse_ports::BackendStatus;

use crate::schemas::{
    AnalysisCacheCountResult, AnalysisCachedCommitParams, AnalysisCachedWipParams,
    AnalysisKeySetParams, AnalysisMarks, AnalysisMarksGetParams, AnalysisMarksSetParams,
    AnalysisPlanParams, AnalysisPrepareParams, AnalysisPreviewResult, AnalysisRunParams,
};

api_method! {
    /// `analysis.prepare`: what would be sent and what it may cost; nothing leaves the machine.
    pub AnalysisPrepare = "analysis.prepare" (AnalysisPrepareParams) -> AnalysisPlan;
    /// `analysis.preview`: the exact prompt of a prepared plan (local).
    pub AnalysisPreview = "analysis.preview" (AnalysisPlanParams) -> AnalysisPreviewResult;
    /// `analysis.run`: sends a prepared plan once consent is given.
    pub AnalysisRun = "analysis.run" (AnalysisRunParams) -> AnalysisResult;
    /// `analysis.cached.commit`: a commit's cached result (no git work).
    pub AnalysisCachedCommit = "analysis.cached.commit" (AnalysisCachedCommitParams) -> Option<AnalysisResult>;
    /// `analysis.cached.wip`: a working-copy area's cached result for a probe.
    pub AnalysisCachedWip = "analysis.cached.wip" (AnalysisCachedWipParams) -> Option<AnalysisResult>;
    /// `analysis.key.status`: where the key comes from and which keychain there is.
    pub AnalysisKeyStatus = "analysis.key.status" (NoParams) -> KeyStatus;
    /// `analysis.key.set`: stores the key in the keychain (never echoed, never logged).
    pub AnalysisKeySet = "analysis.key.set" (AnalysisKeySetParams) -> EmptyParams;
    /// `analysis.key.clear`: removes the stored key.
    pub AnalysisKeyClear = "analysis.key.clear" (NoParams) -> EmptyParams;
    /// `analysis.cli.status`: whether the Claude Code CLI is installed, its version and whether
    /// it is logged in (runs `claude --version` and `claude auth status`; sends no prompt).
    pub AnalysisCliStatus = "analysis.cli.status" (NoParams) -> BackendStatus;
    /// `analysis.marks.set`: a reviewer's mark on a claim.
    pub AnalysisMarksSet = "analysis.marks.set" (AnalysisMarksSetParams) -> EmptyParams;
    /// `analysis.marks.get`: the marks of a result.
    pub AnalysisMarksGet = "analysis.marks.get" (AnalysisMarksGetParams) -> AnalysisMarks;
    /// `analysis.cache.count`: how many results are cached.
    pub AnalysisCacheCount = "analysis.cache.count" (NoParams) -> AnalysisCacheCountResult;
    /// `analysis.cache.clear`: deletes every cached result, pointer and mark.
    pub AnalysisCacheClear = "analysis.cache.clear" (NoParams) -> EmptyParams;
}
