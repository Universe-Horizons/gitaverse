# ADR-0009: The architecture of a repository, discovered from evidence

- **Status:** Proposed; "Flows with Claude" decided by the owner on 2026-12-17, with his decisions D9, D10 and D11 of the same day (below)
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

**Discovery.** Detectors read file texts the application layer gives them and return facts; `assemble` alone builds elements, so ids stay stable and merging consistent. Manifests, deployment files, pipelines and schemas are read with real parsers; source code with scanners. `.env` files pass through `env_names_only` before anything reads them. Test data folders, test code, build scripts, benches and examples are never taken for parts of the program, and the coverage says how many files were left out. Nothing under a folder named exactly `examples` is read at all, at any depth: neither its deployment files (the owner's decision D9 of 2026-12-17, answer A) nor an example app's package manifests, schemas and configuration names (decision D11 of 2026-12-17, answer A: "Leave example apps out too"), because an example is not the system; one note of the Overview counts them. A use found in a library package is also stated, as inferred, for every program built from that package. Budgets (directories, files listed and read, bytes, elements per kind) are reported in the model's coverage when they are hit. Files are read in priority order, so a cut costs the least certain evidence first; since 2026-12-18 up to 32 are read at once (a file kept only in a cloud drive is downloaded by its first read, and downloads run in parallel), but every decision is still made in priority order, so a cut still costs the least certain evidence first and the result is the one of reading them one by one. The walk never enters Xcode's build folder `DerivedData` nor a copy of it whose name goes on after `-`, `.`, `_` or a space (`DerivedData-gestures`); a name that goes on with a letter or a digit (`DerivedDataService`) is a folder of its own and is walked.

**The last model of a working folder (amended 2026-12-18).** The app's data also holds the last model of each working folder, bounded (256 folders and 64 MiB, a model above 8 MiB not kept), with the fingerprint of what made it: the stats of the files discovery reads (never their contents), the rules, the folder's tree and the app's build. A scan whose fingerprint matches reads no file; a new build (or a rebuilt executable) reads every folder once again, and "Clear analysis cache" empties them. The stats include the inode, so a file replaced by another of the same size and time is read again, but not the change time, which a cloud drive moves at every eviction; a file rewritten in place with the same size and its old time put back is the one change the fingerprint misses, and Refresh, which always reads every file again, shows it.

**Colour.** A part's tone (which of ten kinds colours it) is derived, never stored, by one set of functions in `arch-model` that the view model and the export both call, so a part has one colour in the app and on GitHub. Every meaning has a second signal besides colour: an icon and a word for a kind, a badge with an icon and a word for a status, a number for an age. The palette is a proposal until the owner approves it.

**Change over time.** `diff` pairs elements by id, then by secondary key, and compares semantic attributes only; evidence and its lines, confidence, notes, coverage and the detectors number are never compared. A baseline is the saved model, a commit, a tag or a number of days; models are cached by commit and detectors version. The age of a part comes from the history (a bounded bisection of the first-parent commits of the last 90 days), never from file dates, and what the history cannot prove is said as a range.

**Reading a commit's tree (port addition).** Reading the architecture at a commit needs every file of its tree. `BlobPort::ls_tree` lists one directory per call, so a walk costs one git process per directory, which is slow on large trees and on every baseline and age bisection step. Wave 4 adds `BlobPort::ls_tree_recursive(repo, rev, limit)`, returning a `TreeListing` (every blob and submodule entry with repository paths, sorted by path bytewise, at most `limit` of them and `truncated` when there were more). It is a defaulted Rust addition: the default walks breadth first with `ls_tree`, so fakes, the in-memory read model and other engines answer it unchanged, while the git engine answers it with one `git ls-tree -r -z --long` on the revision's root tree and stops git once the limit is passed. The composite engine routes it and the recorder names it; `ls_tree` and its callers are unchanged.

**Export.** One Markdown document between markers, a legend and six sections, each a Mermaid block with its evidence table and notes. Nodes carry their own fill, border and text colours, so the diagrams read on GitHub's light and dark pages. No date, commit id or count that changes without a change of the architecture is written; exporting twice gives identical bytes; text outside the markers is never touched.

**The model crosses the API as it is.** The `architecture` group returns the application layer's records unchanged, the model and the saved document included, and the view model reads them; it does not copy them into DTOs or view records. One schema then serves the saved file, the cache, the wire and the view, and there is no second copy of some thirty records to keep in step with the first (`ElementId` is serde-transparent, so the wire still carries plain strings). It needs two edges: `gitaverse-ui-model` depends on the pure crate `arch-model`, as it already depends on `change-map`; and the group names the service and the model through the `gitaverse-application` facade (`gitaverse_application::architecture`, which re-exports the model as `architecture::model`), so it keeps the rule that a group depends only on `api` and the application layer.

## Flows with Claude (2026-12-17)

Decided by the owner on 2026-12-17 (decision J4 of the feature's plan, answer A).

**Context.** The owner's brief asks for the 2 to 4 key runtime flows of a repository, drawn as sequence diagrams, with their failure and retry paths. The deterministic model knows the parts, the links between them and the entry points (routes, webhook handlers, queue consumers, scheduled jobs), but not which flows matter, in which order the calls happen or where a failure is handled. That needs judgment, so it needs a language model. ADR-0007 lets "Analyse with Claude" send the hunks of one change only; a flow has to be read from code that did not change.

**Options considered.**

1. *No flows.* Nothing new leaves the machine, but the owner's brief is not met: the Flows tab would show the deploy pipeline only.
2. *Deterministic flows only.* Chains of model relations from each entry point. Nothing leaves the machine, but a chain of links is not a flow: it has no order of calls, no failure or retry branch and no notion of which flows are key, and on a large repository it is a hairball.
3. *Whole files to Claude.* The most context and the best answers, but it sends far more than a flow needs (configuration, unrelated code, comments), it is the most expensive, and the user cannot review what goes line by line.
4. *Evidence windows to Claude.* The model's catalogue and numbered windows of the cited lines only: the lines around the deterministic evidence of the parts a flow can pass through (route handlers, SDK call sites, queue producers and consumers, webhook handlers), a few lines of context each.

**Decision.** Option 4, under the trust model of ADR-0007:

- **What is sent.** The catalogue (ids, names, kinds, relations, entry points) and the evidence windows: numbered lines of source files around deterministic evidence, 12 lines of context each side. A short file that a window covers from its first line to its last (with 12 lines of context, a file of about 25 lines or fewer) is sent whole, and the dialog marks it "the whole file" on its row; no other file is sent whole. The owner kept this on 2026-12-17 (decision D10, answer A: "Keep it, marked in the dialog"): the rule is never a whole file without saying so, and the user sees each whole file in the list and in the exact prompt, and can untick it, before **Send**. Never binary, git-ignored, secret-path, secret-content or submodule files (ADR-0007's exclusions, not overridable); never a value of an environment variable. A window's file that is a symbolic link, that lies under a folder that is a symbolic link (even one pointing inside the repository; checked before git is asked), or whose real path leaves the repository, counts as missing and is listed as unreadable.
- **The same consent, preview and choke point.** Nothing is sent before the user confirms in the consent dialog of "Analyse with Claude", which lists the files and lines that go, lets the user leave files out, and for flows opens with the whole exact prompt shown (its lines wrap, so every character is reached by scrolling down); preparing and previewing are local. Unlike the analysis, flows ask before every request that sends: a recorded consent never lets a flows request through on its own (the dialog says "Flows ask before every request"). Only a request answered from the cache, which sends nothing, needs no consent. The whole rendered prompt passes the secret scan of `gitaverse-app-analysis` (`secrets.rs`), and any hit fails closed: nothing is sent, and the error names the source and the rule, never the text. Repository text is untrusted data: it goes inside a fence with a random id, every text outside the window bodies is JSON-escaped, the call has no tools, and the answer is rendered as plain text.
- **The same backends, key, caps and cache rules.** The Claude Code CLI with the user's own login or the Messages API with a key (`analysis.backend`), the same key lookup (the environment variable, then the keychain, read once per run), the same cost estimate, consent threshold and spending cap, and `analysis.maxInputTokens` bounds the windows. A result is cached under the repository's key and the hash of the exact prompt with the model, effort, backend and prompt version, so the same request is never paid twice and a different one never gets an old answer. The application crate sends through `ModelGateway` of `gitaverse-app-analysis` (the backend choice, the key lookup, the CLI error mapping), which `AnalysisService` uses too, so there is no second copy of that code.
- **Git repositories only, and the same switches.** Only git says which files are ignored, so a folder without git gets no flows; its Flows tab says that flows need a git repository. The two `analysis.enabled` switches (every repository; this repository) turn flows off exactly as they turn "Analyse with Claude" off, before anything is prepared.
- **Verification.** Every step must cite ids of the request, name two elements of the model, be backed by a deterministic relation between them (or stay inside one container), and cite a window in the calling container's source. Uncited or unproven steps are dropped and counted one by one, and a flow shorter than two valid steps is dropped. A flow about money, authentication or an external callback that cites no failure or retry branch gets an automatic note that says so.
- **Its own consent record.** Consent for flows is a document of its own per repository (`architecture-consent/<repository key>`), compared with the flows prompt's own version (`consent::need_with_version` and `SendFacts::record_with_version`), so a change of the analysis prompt never changes the flows' reasons, and the reverse. The record only gives the dialog its reasons (first time, model, effort, backend or prompt changed, new files); when none applies, the reason is `everyRequest`.
- **No test reaches a model.** Tests use `FakeLanguageModel` and `InMemorySecretStore`; `cargo xtask check-test-egress` enforces it.

**What is new compared with ADR-0007.** Lines of code that did not change leave the machine, after consent. Until now only the hunks of one change the user chose to analyse were sent; flows send windows of the repository's current code, which the user sees, file by file and line by line, in the consent dialog and the exact prompt before every request that sends. Everything else (consent, exclusions, the secret choke point, the backends, the caps and the cache) is ADR-0007's.

**Consequences.**

- The Flows tab can show the key flows with their failure and retry branches, each step cited and marked "AI, cited"; without Claude it still shows the deploy flow and the candidate entry points.
- More of a repository's code can leave the machine than before, always behind the consent dialog, asked before every request; whole files only when a short file fits in a window, marked as such, and never for a folder without git.
- A flows request costs more than a change analysis; the estimate, the threshold and the spending cap are the same, and the user sees the estimate before sending.
- `gitaverse-app-analysis` gains `ModelGateway`, versioned consent functions, `consent::consent_document` and a public `sha256_hex`, so the flows code reuses them instead of copying them; "Analyse with Claude" behaves as before.
- The flows prompt's fixed parts stay under 16 KiB, because the Claude Code backend puts them on its command line (`MAX_COMMAND_LINE` in `gitaverse-adapter-claude`).

## Consequences

- Five pure crates are testable with golden files and no git; each has one owner while it is built.
- The repository gains a file (`.gitaverse/architecture.json`) only when the user saves; a first look leaves nothing behind.
- The model's canonical form makes the saved file and the export diff-friendly, and changes of line numbers alone never show as changes of the architecture.
- The detectors' coverage is limited at first (Cargo, npm and pnpm, Dockerfile, compose, Procfile, hosting files, GitHub Actions, Prisma and SQL); Python, Go, Java, .NET, Kubernetes and the rest come in later waves without changing the records.
- The change map's Core rule gains a pattern of its own for the architecture crates; its brace group already holds six of the eight alternatives a glob may have.
- `toml` (already in the lock file through GPUI) and `yaml-rust2` (new, pure Rust, MIT OR Apache-2.0) become workspace dependencies.
