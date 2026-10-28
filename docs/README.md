# Gitaverse — Project Hub

Central place for everything that is not code: planning, sprints, versions, product/technical documentation and infrastructure.

> Rule: this folder contains **only Markdown (`.md`) files**.

## Map

| Area | Path | What lives there |
|---|---|---|
| Management | [`management/`](management/) | Vision, roadmap, backlog, sprints, decisions (ADRs) |
| Versions | [`versions/`](versions/) | Versioning policy, release plan, release notes |
| Documentation | [`documentation/`](documentation/) | Product features, architecture, contributing guides |
| Infrastructure | [`infrastructure/`](infrastructure/) | CI/CD, build & packaging, environments, distribution |
| Research | [`research/`](research/) | Competitive analysis (GitKraken feature inventory) |

## Quick links

- [Vision](management/vision.md)
- [Roadmap](management/roadmap.md)
- [Backlog](management/backlog.md)
- [Sprints](management/sprints/README.md) — current: [Sprint 00](management/sprints/sprint-00.md)
- [Decisions (ADRs)](management/decisions/README.md)
- [Versioning & releases](versions/README.md)
- [Feature catalogue](documentation/features.md)
- [Architecture](documentation/architecture.md)
- [Rust coding standards](documentation/rust-coding-standards.md) · [Testing guide](documentation/testing.md) · [Contributing](documentation/contributing.md)
- [Desktop app](documentation/desktop-ui.md)
- [Rust port plan](management/rust-port-plan.md) (TypeScript retired 2026-10-27)
- [Implementation plan (headless core)](management/implementation-plan.md) · [Round 1 report](management/round-1-report.md) · [Round 2 report](management/round-2-report.md)
- [Infrastructure](infrastructure/README.md)
- [GitKraken feature research](research/gitkraken/README.md)

## Conventions

- File names: `kebab-case.md`.
- Dates: ISO 8601 (`YYYY-MM-DD`).
- Every doc starts with a `# Title` and a short purpose line.
- Status tags: `Planned`, `In progress`, `Done`, `Dropped`.
- Priority tags: `P0` (MVP must-have), `P1` (important), `P2` (nice to have), `P3` (later).
