# gitaverse-api-architecture parity

Rust-only (no TypeScript package): the `architecture` method group over `ArchitectureService` ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md)). It ports no TypeScript module and has no TS test file rows. Results are the application layer's records as they are; this crate declares no copy of them.

| Method or event | Params | Result |
| --- | --- | --- |
| `architecture.discover` | `{root, repoId?}` | `Discovered` (`{model, saved: missing \| present \| newer \| invalid, savedDocument}`) |
| `architecture.saved.read` | `{root}` | `ArchDocument \| null` |
| `architecture.saved.write` | `{root, document}` | `{}` |
| `architecture.export.preview` | `{root, model, choice?, sections}` | `ExportPlan` (`{files, preview, recommended, readmeLines}`) |
| `architecture.export.write` | `{root, model, choice?, sections}` | `{written}` |
| `architecture.excerpt` | `{root, path, start, lines}` | `Excerpt` |
| `architecture.progress` (event, every connection) | | `{root, phase: listing \| reading \| assembling, files}` |

An export `choice` is `{kind: readme}`, `{kind: docs}` or `{kind: other, path}`.

Tests: `tests/architecture.rs` (registration, non-objects and unknown keys, each validation rule, the JSON round trips and wire names, progress events, the saved document, the service's error codes).
