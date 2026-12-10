# gitaverse-app-architecture parity

Rust-only (no TypeScript module): the application service of a repository's architecture ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md), `docs/management/rust-port-plan.md` §2). It ports no TypeScript module and has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `ArchitectureService::discover` | walks the folder through `FileSystemPort` (skip rules, cache tag, git's ignored folders, no symbolic links, 20,000 directories and 200,000 files), plans, reads (sizes, binary sniff, `.env` names only), runs discovery on the blocking pool, redacts a flagged `matched` text, reports the saved file | `src/walk_tests.rs`, `src/service_tests.rs`, `tests/architecture_int.rs` (the golden model of the shop v3, the ignored folder never read) |
| `read_saved`, `write_saved` | `.gitaverse/architecture.json`: a newer file is refused and never overwritten, the same bytes are not written again | `src/service_tests.rs`, `tests/architecture_int.rs` |
| `export_preview`, `export_write` | the recommended target, the chosen one, the files as kinds and numbers, the lint of the documents before anything is written | `src/export_tests.rs`, `src/service_tests.rs`, `tests/architecture_int.rs` (git status after an export) |
| `excerpt` | the cited lines with 3 lines of context, 400 characters per line, values of `.env` files masked | `src/excerpt_tests.rs`, `src/service_tests.rs` |
| staying inside the folder | the real path of a target's parent is inside the folder's real path and the target is no symbolic link, for every write and every excerpt | `src/paths_tests.rs`, `src/service_tests.rs` |
| records | `Phase`, `Progress`, `SavedFile`, `Discovered`, `ExportChoice`, `ExportRequest`, `ExportChange`, `ExportFile`, `ExportPlan`, `Excerpt`; the eight that cross the API derive serde | `src/tests.rs` (the JSON of each, compared with a `json!` value, and read back equal) |
| `ArchSettingsSource` | the layers of the components (`ui.diffLayers` with the repository's override), implemented for `SettingsService` | `src/service_tests.rs` |
