# gitaverse-app-architecture parity

Rust-only (no TypeScript module): the application service of a repository's architecture ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md), `docs/management/rust-port-plan.md` §2). It ports no TypeScript module and has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `ArchitectureService` | `discover`, `read_saved`, `write_saved`, `export_preview`, `export_write`, `excerpt` | scaffold: every method answers `Unsupported` (`architecture.notBuilt`) |
| records | `Phase`, `Progress`, `SavedFile`, `Discovered`, `ExportChoice`, `ExportRequest`, `ExportChange`, `ExportFile`, `ExportPlan`, `Excerpt`; the eight that cross the API derive serde | `src/tests.rs` (each of the eight is `Serialize + DeserializeOwned`) |
| `ArchSettingsSource` | the layers of the components (`ui.diffLayers` with the repository's override), implemented for `SettingsService` | none yet |
