# gitaverse-api-analysis parity

Rust-only (no TypeScript package): the `analysis` method group over `AnalysisService` (step S3 of the change-analysis plan, ADR-0007). It has no TS test file rows.

| Method or event | Params | Result |
| --- | --- | --- |
| `analysis.prepare` | `{repoId, spec, excluded?, probe?}` | `AnalysisPlan` |
| `analysis.preview` | `{planId}` | `{text}` |
| `analysis.run` | `{repoId, planId, acceptConsent}` | `AnalysisResult` |
| `analysis.cached.commit` | `{repoId, oid}` | `AnalysisResult \| null` |
| `analysis.cached.wip` | `{repoId, area, probe}` | `AnalysisResult \| null` |
| `analysis.key.status` | `{}` | `{source, backend}` |
| `analysis.key.set` | `{key}` | `{}` |
| `analysis.key.clear` | `{}` | `{}` |
| `analysis.cli.status` | `{}` | `BackendStatus` (`{kind: notLocal \| notFound \| found, version?, login?, authMethod?}`): runs `claude --version` and `claude auth status`, never a prompt |
| `analysis.marks.set` | `{repoId, resultKey, claimId, mark}` | `{}` |
| `analysis.marks.get` | `{repoId, resultKey}` | `{claimId: mark}` |
| `analysis.cache.count` | `{}` | `{count}` |
| `analysis.cache.clear` | `{}` | `{}` |
| `analysis.progress` (event, repository scope) | | `{repoId, planId, phase}` |
| `analysis.cacheOffer` (event, every connection) | | `{repoPath}` |

Tests: `tests/analysis.rs` (registration, validation, the key never echoed, logged or repeated in an error, progress scoped to the repository, an offline run).

Deviations from the plan: `analysis.cached.wip` takes the probe given to `analysis.prepare` instead of separate index and status fields; `analysis.marks.get` and `analysis.cache.count` are added (the dialog asks the count after `analysis.cacheOffer`, so the event carries none); there is no `sensitive_params` registration flag, because the server never logs parameters and `ApiKeyParam` deserialises straight into a `Secret` with a fixed error message.

`AnalysisPlan` gains `backend` and `budgetUsd` (and `key` is `null` for the Claude Code backend); `AnalysisResult` gains `backend` and `costReported` (2026-11-02, the Claude Code backend).
