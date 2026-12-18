//! Flows with Claude over the core's `architecture.flows.*` methods (Rust addition, F-200;
//! ADR-0009): one service method per bridge method, and the mapping of the core's records
//! (`gitaverse_application::architecture`) into the view model's
//! (`gitaverse_ui_model::architecture`).
//!
//! Plans and failures are mapped exactly as the analysis' are (`analysis.rs`): the same
//! functions turn the files, the exclusions, the consent and the availability into the view's,
//! and a failure is an [`AnalysisError`] that keeps its kind, usage, cost and secret source and
//! rule. Nothing here sends anything: the core sends only after `accept_consent`.

use std::sync::Arc;

use gitaverse_api_architecture::methods::{
    ArchitectureFlowsCached, ArchitectureFlowsPrepare, ArchitectureFlowsPreview,
    ArchitectureFlowsRun,
};
use gitaverse_api_architecture::{
    ArchitectureFlowsCachedParams, ArchitectureFlowsPrepareParams, ArchitectureFlowsPreviewParams,
    ArchitectureFlowsRunParams,
};
use gitaverse_application::architecture as core;
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::BridgeResult;
use gitaverse_ui_model::analysis::{AnalysisError, Usage};
use gitaverse_ui_model::architecture::{
    ArchCachedFlows, ArchFlows, ArchFlowsPlan, ArchModel, FlowWindow, FlowsDropped,
};

use super::analysis::{
    analysis_error, backend_of, consent_of, cost_range_of, effort_of, enabled_of, excluded_of,
    planned_of,
};
use super::{RepoService, bridge_error};

// ------------------------------------------------------------------ mapping

/// The view's flows plan of the core's: the analysis plan's facts without a target, and the
/// windows in the prompt's order. The files that go carry the bytes of their windows.
pub fn flows_plan_of(p: &core::FlowsPlan) -> ArchFlowsPlan {
    let a = &p.plan;
    ArchFlowsPlan {
        plan_id: Arc::from(a.plan_id.as_str()),
        included: a.included.iter().map(planned_of).collect(),
        excluded: a.excluded.iter().map(excluded_of).collect(),
        windows: p
            .windows
            .iter()
            .map(|w| FlowWindow {
                id: Arc::from(w.id.as_str()),
                path: Arc::from(w.path.as_str()),
                start: w.start,
                lines: w.lines,
                whole_file: w.whole_file,
            })
            .collect(),
        bytes: a.bytes,
        est_input_tokens: a.est_input_tokens,
        est_output_tokens: a.est_output_tokens,
        est_cost_usd: cost_range_of(&a.est_cost),
        model: Arc::from(a.model.as_str()),
        effort: effort_of(a.effort),
        max_tokens: a.max_tokens,
        backend: backend_of(a.backend),
        budget_usd: a.budget_usd,
        consent: consent_of(&a.consent),
        enabled: enabled_of(a.enabled),
    }
}

/// The view's flows of the core's result: the flows and the descriptions are the model's own
/// types and are handed on.
pub fn flows_of(r: core::FlowsResult) -> ArchFlows {
    ArchFlows {
        flows: r.flows,
        descriptions: r.descriptions,
        dropped: FlowsDropped {
            steps: r.dropped.steps,
            flows: r.dropped.flows,
            descriptions: r.dropped.descriptions,
        },
        notes: r.notes,
        usage: Usage {
            input: r.usage.input,
            output: r.usage.output,
            cache_creation: r.usage.cache_creation,
            cache_read: r.usage.cache_read,
        },
        cost_usd: r.cost_usd,
        cost_reported: r.cost_reported,
        served_model: Arc::from(r.served_model.as_str()),
        backend: backend_of(r.backend),
        result_key: Arc::from(r.result_key.as_str()),
    }
}

/// The view's cached flows of the core's: the time is already in milliseconds.
pub fn cached_flows_of(c: core::CachedFlows) -> ArchCachedFlows {
    ArchCachedFlows {
        result: flows_of(c.result),
        made_at_ms: c.made_at_ms,
        left_out: c.left_out,
    }
}

// ------------------------------------------------------------------ calls

impl RepoService {
    /// `architecture.flows.prepare`: the evidence windows a flows prompt about `model` would
    /// send for the repository at `repo_path`, with the user's `excluded` flips, what is never
    /// sent and what it may cost. Local: nothing is sent.
    ///
    /// # Errors
    ///
    /// The core's failure as an [`AnalysisError`] (analysis turned off, a secret in the prompt,
    /// not a git repository, ...), or the failure to open the repository.
    pub async fn architecture_flows_prepare(
        &self,
        repo_path: &str,
        model: &ArchModel,
        excluded: Vec<String>,
        o: &CallOptions,
    ) -> Result<ArchFlowsPlan, AnalysisError> {
        let s = self.scoped(None, o);
        let repo_id = self
            .session_for(repo_path, &s.opts)
            .await
            .map_err(|e| AnalysisError {
                message: e.message,
                ..AnalysisError::default()
            })?;
        let plan = self
            .client
            .call::<ArchitectureFlowsPrepare>(
                ArchitectureFlowsPrepareParams {
                    repo_id,
                    model: model.clone(),
                    excluded,
                },
                &s.opts,
            )
            .await
            .map_err(|e| analysis_error(&e))?;
        Ok(flows_plan_of(&plan))
    }

    /// `architecture.flows.preview`: the exact prompt of a prepared plan (local).
    ///
    /// # Errors
    ///
    /// The core's error when the plan expired.
    pub async fn architecture_flows_preview(
        &self,
        plan_id: &str,
        o: &CallOptions,
    ) -> BridgeResult<Arc<str>> {
        let s = self.scoped(None, o);
        self.client
            .call::<ArchitectureFlowsPreview>(
                ArchitectureFlowsPreviewParams {
                    plan_id: plan_id.to_owned(),
                },
                &s.opts,
            )
            .await
            .map(|r| Arc::from(r.text.as_str()))
            .map_err(|e| bridge_error(&e))
    }

    /// `architecture.flows.run`: sends a prepared plan once; `accept` records the consent.
    /// Without it the core sends nothing and answers "consent required".
    ///
    /// # Errors
    ///
    /// The core's failure as an [`AnalysisError`] (consent required, cut off, refused, a secret
    /// in the prompt, ...), with the usage and cost of a charged failure.
    pub async fn architecture_flows_run(
        &self,
        plan_id: &str,
        accept: bool,
        o: &CallOptions,
    ) -> Result<ArchFlows, AnalysisError> {
        let s = self.scoped(None, o);
        let result = self
            .client
            .call::<ArchitectureFlowsRun>(
                ArchitectureFlowsRunParams {
                    plan_id: plan_id.to_owned(),
                    accept_consent: accept,
                },
                &s.opts,
            )
            .await
            .map_err(|e| analysis_error(&e))?;
        Ok(flows_of(result))
    }

    /// `architecture.flows.cached`: the newest flows stored for the repository at `repo_path`,
    /// checked against `model`. Nothing is sent.
    ///
    /// # Errors
    ///
    /// The core's error (analysis turned off, the cache cannot be read).
    pub async fn architecture_flows_cached(
        &self,
        repo_path: &str,
        model: &ArchModel,
        o: &CallOptions,
    ) -> BridgeResult<Option<ArchCachedFlows>> {
        let s = self.scoped(None, o);
        let repo_id = self.session_for(repo_path, &s.opts).await?;
        self.client
            .call::<ArchitectureFlowsCached>(
                ArchitectureFlowsCachedParams {
                    repo_id,
                    model: model.clone(),
                },
                &s.opts,
            )
            .await
            .map(|found| found.map(cached_flows_of))
            .map_err(|e| bridge_error(&e))
    }
}
