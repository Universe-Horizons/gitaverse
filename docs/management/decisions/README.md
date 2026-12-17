# Architecture Decision Records (ADRs)

One file per decision: `NNNN-short-title.md`, using [`_template.md`](_template.md).

| ADR | Title | Status |
|---|---|---|
| [0001](0001-tech-stack.md) | Tech stack | Accepted; superseded in part by ADR-0004 |
| [0002](0002-core-architecture.md) | Core architecture and package boundaries | Accepted |
| [0003](0003-testing-strategy.md) | Testing strategy | Accepted |
| [0004](0004-rust-and-gpui.md) | Rust and GPUI | Accepted; amended by ADR-0006 |
| [0005](0005-http-and-watcher.md) | HTTP client and file watcher | Accepted |
| [0006](0006-gpui-spike.md) | GPUI spike, revision policy, packaging, updater and accessibility | Accepted |
| [0007](0007-claude-change-analysis.md) | Change analysis with Claude: deterministic evidence first | Proposed (evidence and backend; the smoke-test outcome is open) |
| [0008](0008-macos-pen-unsafe-exception.md) | Pen pressure on macOS, the first exception to "no unsafe code" | Proposed (its manual test plan has not been run in full); amended 2026-12-01 and 2026-12-02 |
| [0009](0009-repository-architecture.md) | The architecture of a repository, discovered from evidence | Proposed; flows with Claude (evidence windows of unchanged code, after consent) decided 2026-12-17 |
