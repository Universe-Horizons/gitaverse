# gitaverse-arch-detect parity

Rust-only (no TypeScript package): part of the repository architecture feature ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md), `docs/management/rust-port-plan.md` §2). It ports no TypeScript module and has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `skip_dir`, `is_test_data`, `CACHE_TAG` | the walk rules of design.md §6.1: the folders a walk never enters, and the folders whose files are test data | `src/walk_tests.rs` |
| `plan`, `Budget`, `Budget::quick`, `ReadPlan` | the files the detectors want, test data and test code left out, by role then path, within the budgets, with a `Cut` per limit hit; a budget without source files (`source_files`, off in the quick budget of the folder home's summaries) leaves them out with no `Cut` | `src/plan_tests.rs`, `tests/pipeline.rs` |
| `assemble`, `DiscoverOptions` | the eleven assembly rules of design.md §6.5: containers (variant compose files are overlays), components and layers, external systems, configuration names, environments, pipelines, actors, data, the deploy flows, notes and coverage, the limit on elements per kind, canonical form | `src/assemble_tests.rs`, `tests/golden_models.rs`, `tests/pipeline.rs` |
| `discover`, `DETECTORS_VERSION`, `env_names_only`, `product_of_image`, `Product` | the pure pipeline: test data and test code left out whatever the caller passes, every detector, assembly, the coverage and its notes | `tests/golden_models.rs` (`tests/golden/models/*.expected.json`, checked against each fixture's `truth.json`), `tests/pipeline.rs` (budgets, test data, test code, the secret marker, any order of the input), `tests/e2e_export.rs` (`tests/golden/e2e/*.expected.txt`), `tests/gitaverse_itself.rs`, `benches/discover.rs` |

The fixtures are `tests/fixtures/{polyglot/v1,polyglot/v2,polyglot/v3,cargo-mini,pnpm-mini}`; the tests read them with the walk of the `discover` example (`examples/discover/walk.rs`), so a test reads a folder exactly as the demo command does. The golden models and documents are re-recorded with `GOLDEN_RECORD=1 cargo test -p gitaverse-arch-detect --test golden_models --test e2e_export`; review the diff. The documents are stored as `.txt` so that `cargo xtask check-docs` does not read them as Markdown.

`cargo run -p gitaverse-arch-detect --example discover -- <folder> [--out <dir>] [--baseline <folder>]` discovers a folder, prints a summary and writes `architecture.json` and `architecture.md`.

Choices the design leaves open, made here:

- A package that only declares a workspace (no dependency, no deployable of its own, such as the shop's root `package.json`) is the system itself and not a component; its name names the system.
- A compose variant's deployment carries no platform (the overlay states an image, not where it runs); a hosting file without an environment (`fly.toml`) places its directory's containers in `production`. Base compose services run in `local` on the platform "Docker Compose".
- A job that names an environment is a deploy job, and its gate is `EnvironmentApproval` unless the workflow only starts by hand (`ManualTrigger`). One note says that approval rules are kept by the hosting service.
- A compose `depends_on` becomes a `Uses` link labelled "depends on" only when nothing else links the two containers.
- A compose service whose image names a registry the catalogue knows links its container to that registry ("pulls image"); a workflow step that publishes such an image links its job to it ("pushes image", `Builds`).
- Cuts read "<n> files is the limit (<m> files were left out)" under the limits `files listed`, `files read`, `bytes per file`, `bytes in all`, and "<kind>: <n> is the limit (<m> were left out)" under `elements per kind`; the walk of the example adds `directories`.
