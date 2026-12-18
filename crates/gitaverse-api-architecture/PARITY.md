# gitaverse-api-architecture parity

Rust-only (no TypeScript package): the `architecture` method group over `ArchitectureService` ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md)). It ports no TypeScript module and has no TS test file rows. Results are the application layer's records as they are; this crate declares no copy of them, except the baselines, which the service answers as pairs and the group serves as plain records (`ArchitectureBaselineRevisions`).

| Method or event | Params | Result |
| --- | --- | --- |
| `architecture.discover` | `{root, repoId?, fresh?}` | `Discovered` (`{model, saved: missing \| present \| newer \| invalid, savedDocument}`) |
| `architecture.saved.read` | `{root}` | `ArchDocument \| null` |
| `architecture.saved.write` | `{root, document}` | `{}` |
| `architecture.export.preview` | `{root, model, choice?, sections, changes?}` | `ExportPlan` (`{files, preview, recommended, readmeLines}`) |
| `architecture.export.write` | `{root, model, choice?, sections, changes?}` | `{written}` |
| `architecture.excerpt` | `{root, path, start, lines}` | `Excerpt` |
| `architecture.discoverAt` | `{repoId, rev}` | `DiscoveredAt` (`{model, oid, time, cached}`) |
| `architecture.baselines` | `{repoId}` | `{head: {oid, time, summary} \| null, commitsAgo: [{commits, oid, time, summary}], daysAgo: [{days, oid, time, summary}], tags: [{name, oid, time, summary}]}` |
| `architecture.ages` | `{repoId}` | `Ages` (`{head, windowDays, parts: {"<element id>": {by, after?, exact}}, probes, cut}`) |
| `architecture.summary` | `{roots}` (1 to 64 folders) | `{summaries: [RootSummary]}` (`{root, source: saved \| quick \| nothing, services, dataStores, cachesOnly, externals, counts, drift?: {added, removed}}`) |
| `architecture.excerptAt` | `{repoId, rev, path, start, lines}` | `Excerpt` |
| `architecture.cache.clear` | `{}` | `{}` |
| `architecture.progress` (event, every connection) | | `{root, phase: listing \| reading \| assembling, files}` |

An export `choice` is `{kind: readme}`, `{kind: docs}` or `{kind: other, path}`. An export's `changes` is `{since, base}`: the label of a pinned baseline (one line of 1 to 80 characters) and its model; the document then starts with the section "What changed since `since`".

Tests: `tests/architecture.rs` (registration, non-objects and unknown keys, each validation rule, the JSON round trips and wire names, progress events, the saved document, the service's error codes, and the methods of a repository's history over the in-memory read model). Every time is a commit's author time, in Unix seconds.
