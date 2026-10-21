# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Project hub in `docs/` for management, sprints, versions, documentation and infrastructure.
- Vision, roadmap, backlog, Sprint 00 and ADR-0001 (tech stack, proposed).
- Desktop stack research in `docs/research/desktop-stack/` (18 candidates scored), with the recommendation added to ADR-0001 and `architecture.md`.
- Versioning policy, release plan and release checklist.
- GitKraken feature research in `docs/research/gitkraken/` (7 areas) and a feature catalogue of 189 features in `docs/documentation/features.md`.
- `README.md` and `CHANGELOG.md`.
- ADR-0001 accepted (Electron + TypeScript, git CLI engine, headless core first).
- ADR-0002 (core architecture and package boundaries) and ADR-0003 (testing strategy); `architecture.md` rewritten for the headless core; new `coding-standards.md`, `testing.md` and the module-level `implementation-plan.md` (24 Round 1 modules in 8 waves, later waves scoped, feature traceability).
- Headless core Round 1 (modules M-01 to M-24): 16 TypeScript workspace packages with no UI and no Electron.
  - Basics:
    - kernel primitives: `Result`/`AppError`, cancellation, caches, event bus, `Secret` redaction;
    - domain model;
    - columnar commit-graph store and lane layout;
    - hunk/line patch algebra and text codecs.
  - Git and OS ports and adapters:
    - ports for git, the OS and GPG;
    - streaming git porcelain parsers with golden corpora;
    - hardened git execution (command builder, scheduler, `cat-file` pool, stderr classifier);
    - git CLI read and write engines with contract suites;
    - Node adapters (spawner, file system, two-level watcher, store, HTTP, logging) and a GPG/SSH signing adapter.
  - Application:
    - repository sessions with locking and refresh;
    - persisted app state;
    - query services (graph, log, status, diffs, history);
    - a command pipeline with an undo/redo journal;
    - local operations (staging down to lines, commit/amend, branches, tags, stashes, reset/revert, worktrees, submodules, ignore, init templates, hooks);
    - a commit signing service.
  - API and host:
    - a typed API (zod schemas, in-process and MessagePort transports, event stream) and the local operations API;
    - the `createCore()` composition root and the `git-averse-core` dev CLI. This reaches the 0.1 and 0.2 core milestones.
  - Test support: test doubles, an isolated git environment and fixtures, and an application scenario harness. There are 6,110 tests with 99.3 % line coverage.
- Monorepo tooling: TypeScript project references, Vitest projects, ESLint with boundaries, dependency-cruiser, Prettier, Stryker, a traceability check, and CI (`check.yml`, `mutation.yml`).
- Round 1 report (`docs/management/round-1-report.md`).

