# gitaverse-app-analysis parity

Rust-only (no TypeScript module): "Analyse with Claude", the backend of boards B (impact map), C (gained / lost ledger) and D (review tour) of the change-analysis plan (step S3, ADR-0007). It has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `collect` | the change (a commit against its first parent, staged or unstaged) with fixed diff options; exclusions (binary, ignored through `StatusPort::ignored_paths`, secret path, secret content with rule and line, submodule, generated, too large, user); the old text (blob) and the new text (hunks applied) for the extractor; the commit message | `src/collect.rs`, `tests/analysis_int.rs` |
| `evidence` | `extract_file` one file per `BlockingPool` job, `link`; the dependent search over unchanged Rust files (2,000 files, 32 MiB, 50 candidates; the same filters before reading, files with a credential skipped); `prune` with stable ids | `src/evidence.rs`, `tests/analysis_int.rs` |
| `prompt` | the stable system blocks, the fenced data (random id), JSON escaping of every non-hunk text, prefixed hunk lines; `scan`, the secret choke point by source | `src/prompt_tests.rs` |
| `validate` | tolerant parsing per board and item; existence and kind rules; chain continuity; tour ranges; uncovered hunks and removed public symbols from the evidence; text limits | `src/validate_tests.rs` |
| `cache` | `analysis/` documents: entries, LRU index, commit and working-copy pointers, marks; 32 MiB, 2 MiB per entry, 200 entries; `clear` | `tests/analysis_int.rs` |
| `consent` | the per-repository record (hashed paths, the backend) and when to ask again (`BackendChanged` too) | `src/consent.rs` |
| `cost` | local estimates, prices (`claude-opus-5-5`; unknown otherwise), `estimate_cost_for` (the Claude Code backend prices its input at 1.35×: one cache write and one read), the cost of a finished or failed request | `src/cost.rs` |
| `secrets` | token shapes, credential assignments with placeholders skipped, secret paths | `src/secrets.rs`, `tests/secret_scan_precision.rs` |
| `AnalysisService` | `prepare`, `preview`, `run` (single flight, cache, consent, `count_tokens` or for the Claude Code backend the local estimate, pruning, stop reasons, validation), `cached_commit`, `cached_wip`, `cli_status`, `key_status`, `set_key`, `clear_key`, `set_mark`, `marks`, `cached_count`, `clear_cache`; two backends (`AnalysisBackend`, `analysis.backend`): `AnalysisDeps::claude_code` (default; no key, the keychain untouched, the reported cost, a spending cap from `budget_usd`, `cli_not_found` and `cli_not_logged_in`) and `AnalysisDeps::model` (the API key); the backend is part of the cache key | `src/service_tests.rs` (schema lint, drop order), `tests/analysis_int.rs` (both backends) |

Deviations from the plan: the consent record is its own document (`analysis-consent/<repoKey>`), so the crate does not depend on `app-appstate`; `run` takes the plan id (the plan names its repository); working-copy results are found by the probe given to `prepare`; settings come through `AnalysisSettingsSource` (implemented for `SettingsService`) and repositories through `RepoResolver` (implemented for `RepositoryRegistry`), so the service is tested on real git without the whole registry. `sha256.rs` is a copy of `gitaverse-app-integrations`'s.
