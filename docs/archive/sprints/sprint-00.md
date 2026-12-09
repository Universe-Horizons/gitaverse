# Sprint 00 — Kickoff

> **Archived:** this records how Gitaverse was planned and built during 2026. It is kept for history and is no longer kept up to date.

- **Dates:** 2026-10-20 → 2026-11-02
- **Goal:** Lay the foundations: project hub, competitive research, and tech-stack decision.
- **Target version:** `0.0.1`

## Committed items

| ID | Item | Owner | Status |
|---|---|---|---|
| — | Create project hub (`docs/`), README, CHANGELOG | | Done |
| GA-003 | Complete feature inventory | | Done |
| GA-001 | Choose tech stack (ADR-0001) | | Done |
| GA-004 | Define MVP scope | | Planned |
| GA-002 | Repository + CI skeleton | | Done |

## Notes / daily log

- 2026-10-20 — Project hub, README and CHANGELOG created. Feature research started.
- 2026-10-20 — Feature research done in 7 areas: 189 features catalogued in `documentation/features.md`.
- 2026-10-20 — Desktop stack research done (`research/desktop-stack/`): Electron + TypeScript + git CLI recommended, conditional on a memory gate; Qt 6/C++ runner-up. ADR-0001 still Proposed.
- 2026-10-21 — Headless core Round 1 closed: modules M-01 to M-24 are implemented, reviewed and integrated. The 0.1 and 0.2 core milestones are reached on Linux with git 2.43.
  - The final audit ran build, typecheck, lint, format, depcruise and traceability, all green, then 6,110 tests (4 platform-gated skips). Coverage is 99.32 % lines and 96.72 % branches.
  - Mutation scores: kernel 91.46 %, git-cli-exec 95.07 %, patch 90.91 %, parsers 84.78 %, graph 82.05 %, commands 80.01 %.
  - The audit fixed three defects: refresh after a failed write, tag bulk-delete and rename rollback, and nested `.gitignore` symlink escape.
  - Open items for Round 2:
    - the watcher misses some nested directories (`@parcel/watcher` race);
    - the OS × git matrix and benchmark gates have not run;
    - three test-only git engines to consolidate;
    - the env allowlist (`GNUPGHOME`, `GIT_SSH_COMMAND`) to decide.
  - From now on all workflow agents are Opus or Sonnet. See [Round 1 report](../round-1-report.md).
- 2026-10-21 — Headless core Round 2 closed: modules M-25 to M-50 are implemented, reviewed by Opus and wired into `createCore()`. The 0.3 to 0.6 core milestones are reached on Linux with git 2.43; M-51 (gitoxide addon) is deferred.
  - Prepare step: fixed the watcher race, amended ADR-0002 for the git environment, and replaced the three test-only git engines with the shared real engine.
  - Final audit from a clean build: check green (1,439 modules, no boundary violations); 9,904 unit and 2,124 integration tests pass (4 platform-gated skips). Coverage is 99.19 % lines and 96.40 % branches.
  - Mutation: conflict model 95.06 %, rewrite core 84.03 %.
  - The audit fixed refused `ssh://git@host:port` remote URLs and the GitLab retry backoff.
  - Open items for the UI phase:
    - move the Round 2 ports into `@gitaverse/ports`;
    - run the OS × git matrix and benchmark gates;
    - secure token storage;
    - the Electron memory-gate spike.
  - See [Round 2 report](../round-2-report.md).

## Review

_To fill at sprint end._

## Retrospective

_To fill at sprint end._
