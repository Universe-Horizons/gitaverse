# gitaverse-change-map parity

Rust-only (no TypeScript package): the change map of the desktop's changed-files tree and composition bar (board A of the change-analysis plan, `docs/management/rust-port-plan.md` §2). It has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `glob::Glob` | `*`, `?`, `**`, `{a,b}` over `/`-separated paths, whole-path match; patterns bounded by `MAX_GLOB_LEN` (256), `MAX_ALTERNATIVES` (8 per group, no nesting) and `MAX_EXPANSIONS` (64) | `src/glob.rs`: cases, limits, anchored segments compared in place before the table, and pathological patterns bounded by a step counter (no timing) |
| `layers::LayerMap` | first matching rule wins, else `Other`; `default_rules` maps every crate of this workspace (UI, API + ports, Core, Adapters, Tooling, Docs); `from_spec` reads `ui.diffLayers`; `fingerprint` (SHA-256 of the canonical rules); `layer_of` splits the path once for every pattern (`glob::split_path`, `Glob::matches_segments`) | `src/layers.rs`: every crate directory (checked against `tests/workspace-crates.txt`), root files, spec, fingerprint, a proptest that `layer_of` is total |
| `packages::package_of` | `crates/<n>/`, `packages/<n>/`, `apps/<n>/`, `libs/<n>/`, `cmd/<n>/` | `src/packages.rs` |
| `tests_pairing::path_kind`, `tested_code_candidates` | code, test or docs; the code file a Rust test covers (`tests.rs`, `tests_*.rs`, `*_tests.rs`, `tests/` directories, a crate's `tests/`) | `src/tests_pairing.rs` |

`sha256.rs` is a copy of `gitaverse-app-integrations`'s (a pure crate cannot depend on an application crate).

Deviation from the plan: the crate has no dependencies (the plan named `gitaverse-kernel`); errors are the small `GlobError` enum, which callers turn into their own errors.

When a crate is added to `crates/`, update `tests/workspace-crates.txt` (`LC_ALL=C ls crates`) and the table in `src/layers.rs`; a test fails until both are updated.
