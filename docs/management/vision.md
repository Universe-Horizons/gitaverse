# Vision

**Git-Averse** is a free and open-source Git GUI client, without paywalls for private repositories, organizations or advanced features.

## Problem

In a polished cross-platform Git client, many key capabilities (private/enterprise repos, multiple profiles, integrations, some advanced tools) often require a paid licence.

## Goals

1. A complete core workflow: graph, commit, branch, merge, rebase, stash, conflicts.
2. 100% free, no account required, no telemetry by default.
3. Cross-platform: Linux, Windows, macOS.
4. Fast with large repositories.
5. Extensible: integrations with GitHub, GitLab, Bitbucket, Azure DevOps, Gitea/Forgejo.

## Non-goals (for now)

- Hosted cloud services (cloud workspaces, cloud patches backend).
- Paid tiers.

## Target users

- Developers who want a visual Git workflow.
- Teams that cannot or will not pay for per-seat licences.
- Students and open-source contributors.

## Success metrics

| Metric | Target |
|---|---|
| Opening a 100k-commit repo | < 3 s to first graph render |
| MVP coverage of the core workflow (goal 1) | ≥ 80 % |
| Supported OS | Linux, Windows, macOS |
