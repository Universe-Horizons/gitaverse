# ADR-0009: The architecture of a repository, discovered from evidence

- **Status:** Proposed
- **Date:** 2026-12-10

## Context

The owner asked for three connected things (feature ids F-196 to F-200 in [features.md](../../documentation/features.md)):

1. **A summary of the services of a repository**, discovered from what the code actually contains: map the repository, find every external system, the environments and the key flows, and prove every node and arrow with a file.
2. **A typed component model ("the framework")** that Gitaverse keeps, shows in the app, exports as six Mermaid diagrams to `README.md` or `docs/architecture.md`, and compares over time: what is new, changed or gone.
3. **Colour and indicators everywhere** (his direction of 2026-12-09): every part coloured by its kind, NEW, CHANGED and REMOVED shown on the parts and links, the age of young parts, and the exported diagrams in colour with a legend, never black and white. No meaning may rest on colour alone.

The constraints come from the code base. The core is headless ([architecture.md](../../documentation/architecture.md) §1). Pure crates do no I/O ([rust-coding-standards.md](../../documentation/rust-coding-standards.md) §3). Opening a repository never writes into it. Nothing is lost silently: every budget that is hit is reported. [ADR-0007](0007-claude-change-analysis.md) set the trust model for language models: deterministic evidence first, Claude only orders and explains it, and uncited claims are dropped. Values of environment variables must never be read into the model, only their names.

## Options considered

**Where the model is kept.**

1. *In the repository only* (`.gitaverse/architecture.json`). Versioned with the code, reviewable in a pull request, shared by the team. But discovery would have to write into every repository it opens, and a first look at someone else's repository would leave a file behind.
2. *In the app's data only.* Never touches the repository, but the model is not shared, not versioned and not reviewable.
3. *Both, with different roles.* The repository holds the reviewed model, the user's overrides and the export choices, written only when the user presses Save. The app's data holds a bounded cache of models by commit and detectors version (and, later, paid flows results).

**Where it is shown.**

1. *A tab of its own*, like Imagination's sketchbook. It would separate the architecture from the repository it describes.
2. *A second view of a repository tab*, next to its history. The architecture belongs to the repository, and switching between the two keeps the place.

**How code is read.**

1. *tree-sitter grammars or a language server.* Exact syntax for many languages, at the cost of C builds, binary size and ABI pins (the reasons ADR-0007 gave).
2. *Real parsers for structured files and masked-text scanners for source code*, each saying how sure it is. Manifests, compose files and workflows have real parsers (`toml`, `yaml-rust2`, `serde_json`); source code needs only imports, hosts, configuration names and routes, which scanners over comment- and string-aware text find well enough.

**How the work is split.**

1. *One crate* for the model, the detectors, the pipeline and the export.
2. *Several small pure crates* with one owner each, so that agents can build them in parallel in one worktree without breaking each other's builds.

## Decision

Option 3 for the place, option 2 for the view, option 2 for reading code, option 2 for the split. The design of the feature is the contract between its tasks; its main points are recorded here.

**Crates** (rust-port-plan.md §2 and §3). Five new pure crates at L1, placed in the Core layer of the change map by one new pattern, `crates/*-arch-*/**`:

| Crate | Does |
|---|---|
| `gitaverse-arch-model` | the typed, versioned model, stable ids, evidence, the detectors' facts, the tone of a part, `diff`, validation, canonical JSON, the saved document |
| `gitaverse-arch-manifests` | packages and workspaces, deployables, Dockerfiles, compose files, Procfiles, hosting files, CI workflows, as facts |
| `gitaverse-arch-code` | the catalogue of external systems, import, host and configuration-name matchers, entry points, schema readers |
| `gitaverse-arch-detect` | the walk rules, `plan` (which files to read within budgets), `assemble` (facts to model), `discover` |
| `gitaverse-arch-export` | six Mermaid diagrams in colour with a legend, the "What changed" section, the Markdown document, the README splice, the lint |

Later waves add `gitaverse-app-architecture` (L3: trees, discovery on the blocking pool, cache, save, export), `gitaverse-api-architecture` (L5: the `architecture` method group) and `gitaverse-ui-architecture` (the view). `gitaverse-ui-model` depends on `arch-model` directly, as it already depends on `change-map`: the model is plain data with serde, so there is no second copy of it to keep in step.

**The model.** A C4-shaped model in which every diagram is a projection of one set of records: the system, actors, external systems, containers, components with their layers, entities, relations, environments, pipelines, flows, configuration names and notes. Every element except the system and the actors carries evidence (a file, its lines, what matched, the detector, a confidence); an element that cannot have evidence is not created and becomes a note. `Evidence::matched` is one line of at most 160 characters built from names and key paths, and any text that the kernel's `redact` changes becomes "(redacted)".

**Ids.** `<prefix>:<key>`, built only from an element's natural key (a directory, a name, a catalogue id), never from a counter or from the order of detection: `ctr:services/api#api`, `ext:stripe`, `rel:<from>-><to>#<kind>`. Parts are percent-encoded; a key longer than 160 characters is cut and gets a hash. When two models are compared, elements left unpaired by id are paired by their root directory or their lower-cased name when exactly one candidate exists on each side, and are reported as moved.

**The saved document** (`.gitaverse/architecture.json`). The model as discovered, the user's overrides (rename, note, hide) by id, and the export choices (target, sections, the pinned baseline of "What changed"). Pretty-printed JSON with two-space indents, fields in declaration order, every list sorted, `\n` line ends and a final newline; no timestamp and no commit id, so saving an unchanged model gives the same bytes. A document of a newer version is refused and never overwritten; migrations are numbered steps on `serde_json::Value`. It is written only when the user presses Save; "saved or not" compares by meaning (`same_architecture`), so moved lines or a newer detectors version never make the file "differ".

**Discovery.** Detectors read file texts the application layer gives them and return facts; `assemble` alone builds elements, so ids stay stable and merging consistent. Manifests, deployment files, pipelines and schemas are read with real parsers; source code with scanners. `.env` files pass through `env_names_only` before anything reads them. Test data folders, test code, build scripts, benches and examples are never taken for parts of the program, and the coverage says how many files were left out. A use found in a library package is also stated, as inferred, for every program built from that package. Budgets (directories, files listed and read, bytes, elements per kind) are reported in the model's coverage when they are hit. Files are read in priority order, so a cut costs the least certain evidence first.

**Colour.** A part's tone (which of ten kinds colours it) is derived, never stored, by one set of functions in `arch-model` that the view model and the export both call, so a part has one colour in the app and on GitHub. Every meaning has a second signal besides colour: an icon and a word for a kind, a badge with an icon and a word for a status, a number for an age. The palette is a proposal until the owner approves it.

**Change over time.** `diff` pairs elements by id, then by secondary key, and compares semantic attributes only; evidence and its lines, confidence, notes, coverage and the detectors number are never compared. A baseline is the saved model, a commit, a tag or a number of days; models are cached by commit and detectors version. The age of a part comes from the history (a bounded bisection of the first-parent commits of the last 90 days), never from file dates, and what the history cannot prove is said as a range.

**Reading a commit's tree (port addition).** Reading the architecture at a commit needs every file of its tree. `BlobPort::ls_tree` lists one directory per call, so a walk costs one git process per directory, which is slow on large trees and on every baseline and age bisection step. Wave 4 adds `BlobPort::ls_tree_recursive(repo, rev, limit)`, returning a `TreeListing` (every blob and submodule entry with repository paths, sorted by path bytewise, at most `limit` of them and `truncated` when there were more). It is a defaulted Rust addition: the default walks breadth first with `ls_tree`, so fakes, the in-memory read model and other engines answer it unchanged, while the git engine answers it with one `git ls-tree -r -z --long` on the revision's root tree and stops git once the limit is passed. The composite engine routes it and the recorder names it; `ls_tree` and its callers are unchanged.

**Export.** One Markdown document between markers, a legend and six sections, each a Mermaid block with its evidence table and notes. Nodes carry their own fill, border and text colours, so the diagrams read on GitHub's light and dark pages. No date, commit id or count that changes without a change of the architecture is written; exporting twice gives identical bytes; text outside the markers is never touched.

**The model crosses the API as it is.** The `architecture` group returns the application layer's records unchanged, the model and the saved document included, and the view model reads them; it does not copy them into DTOs or view records. One schema then serves the saved file, the cache, the wire and the view, and there is no second copy of some thirty records to keep in step with the first (`ElementId` is serde-transparent, so the wire still carries plain strings). It needs two edges: `gitaverse-ui-model` depends on the pure crate `arch-model`, as it already depends on `change-map`; and the group names the service and the model through the `gitaverse-application` facade (`gitaverse_application::architecture`, which re-exports the model as `architecture::model`), so it keeps the rule that a group depends only on `api` and the application layer.

## Flows with Claude

Decided in wave 5. The runtime flows (sequence diagrams with failure and retry branches) need judgment, and sending windows of unchanged code to a language model widens ADR-0007's egress rule, which today sends hunks of one change only. The owner decides that widening, with the consent, preview and caching rules, when wave 5 is planned.

## Consequences

- Five pure crates are testable with golden files and no git; each has one owner while it is built.
- The repository gains a file (`.gitaverse/architecture.json`) only when the user saves; a first look leaves nothing behind.
- The model's canonical form makes the saved file and the export diff-friendly, and changes of line numbers alone never show as changes of the architecture.
- The detectors' coverage is limited at first (Cargo, npm and pnpm, Dockerfile, compose, Procfile, hosting files, GitHub Actions, Prisma and SQL); Python, Go, Java, .NET, Kubernetes and the rest come in later waves without changing the records.
- The change map's Core rule gains a pattern of its own for the architecture crates; its brace group already holds six of the eight alternatives a glob may have.
- `toml` (already in the lock file through GPUI) and `yaml-rust2` (new, pure Rust, MIT OR Apache-2.0) become workspace dependencies.
