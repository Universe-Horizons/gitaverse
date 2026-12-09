# Gitaverse documentation

Everything that is not code: how to install and use the app, how it is built and tested, the decisions behind it, and the research it started from.

> Rule: this folder contains **only Markdown (`.md`) files** (`cargo xtask check-docs` enforces it).

## Map

| Area | Path | What lives there |
|---|---|---|
| Documentation | [`documentation/`](documentation/README.md) | Installing, the desktop app, Imagination, architecture, coding standards, testing, contributing, packaging, licences |
| Management | [`management/`](management/) | The vision, the decisions (ADRs), and the Rust port and implementation plans, whose tables the checks read |
| Versions | [`versions/`](versions/) | Versioning policy, release plan, release checklist |
| Infrastructure | [`infrastructure/`](infrastructure/) | The local gate (there is no hosted CI), build and packaging, environments |
| Research | [`research/`](research/) | The comparison of desktop stacks |
| Archive | [`archive/`](archive/README.md) | The round reports, sprints, backlog and roadmap of 2026, kept for history |

## Quick links

- [Installing](documentation/installing.md) · [Desktop app](documentation/desktop-ui.md) · [Imagination](documentation/imagination.md)
- [Contributing](documentation/contributing.md) · [How Gitaverse is built](documentation/how-gitaverse-is-built.md)
- [Rust coding standards](documentation/rust-coding-standards.md) · [Testing guide](documentation/testing.md)
- [Architecture](documentation/architecture.md) · [Decisions (ADRs)](management/decisions/README.md)
- [Feature catalogue](documentation/features.md) · [Vision](management/vision.md)
- [Versioning & releases](versions/README.md) · [Infrastructure](infrastructure/README.md)
- [Desktop stack research](research/desktop-stack/README.md)
- [Rust port plan](management/rust-port-plan.md) (TypeScript retired 2026-10-27) · [Implementation plan (headless core)](management/implementation-plan.md)
- [Archive](archive/README.md): the [Round 1](archive/round-1-report.md) and [Round 2](archive/round-2-report.md) reports, the sprints, the backlog and the roadmap

## Conventions

- File names: `kebab-case.md`.
- Dates: ISO 8601 (`YYYY-MM-DD`).
- Every doc starts with a `# Title` and a short purpose line.
- Status tags: `Planned`, `In progress`, `Done`, `Dropped`.
- Priority tags: `P0` (MVP must-have), `P1` (important), `P2` (nice to have), `P3` (later).
