# gitaverse-ui-architecture parity

Rust-only (no TypeScript component): the Architecture view of a repository or folder tab ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md)). It ports no TypeScript component and has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `ArchitectureView` | observes the store and renders the element `architecture`; the scaffold draws nothing in it yet | `tests/view.rs` |
