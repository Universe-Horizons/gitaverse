# ADR-0007: Change analysis with Claude: deterministic evidence first

- **Status:** Proposed. Records the evidence extractor (step S2 of the change-analysis plan) and the backend of step S3: egress and consent, keychain-or-refuse, the trust model, the secret choke point, redirects, the results cache and the billing rules; and, since 2026-11-02, the Claude Code CLI backend, now the default (see "The Claude Code backend"). The outcomes of both manual smoke tests are still open.
- **Date:** 2026-10-31

## Context

The user approved four boards for a change (a commit, the staged or the unstaged work):

- **A**: a changed-files tree and a composition bar, from git data only. Step S1 built it.
- **B**: an impact map.
- **C**: a gained / lost ledger.
- **D**: a review tour.

B, C and D come from Claude, on demand, behind "Analyse with Claude".

The trust model puts deterministic evidence first. Code finds the changed symbols, the links between them, and the unchanged code that may depend on them. Claude only names, groups and explains that evidence. Every claim Claude makes cites evidence ids, and a claim that cites an unknown or unsuitable id is dropped and counted.

So the evidence has to be:

- exact enough to be trusted;
- cheap enough to compute on every analysis;
- bounded in memory and time;
- honest about what it guessed.

Gitaverse itself is written in Rust, so Rust evidence for this repository comes first.

## Options considered

1. **tree-sitter for every language.** One extractor model for many languages, with exact syntax trees. Each grammar costs binary size, C compilation at build time (with high peak memory), and an ABI pin between the runtime and the grammars. That is a poor trade on a machine where memory and disk are tight, and before we know the heuristics are not good enough.
2. **syn for Rust, plus a hunk-header fallback for everything else.** syn is pure Rust and already in `Cargo.lock` through the proc-macro crates. It is exact for Rust and needs no C toolchain. Other languages get one symbol per hunk, named from git's hunk header (`@@ … @@ fn name(`), marked as a guess.
3. **A language server (rust-analyzer) or the compiler.** This gives exact names and types. It is far too heavy to run on every analysis, needs a built workspace, and is not available for arbitrary repositories.
4. **Regular expressions only.** Cheap, but it cannot match items across the old and new text, and it confuses comments and strings with code.

## Decision

Option 2. The new pure crate `gitaverse-code-evidence` (rust-port-plan.md §3 row) has the following parts.

**Two phases.**

- `extract_file` reads one changed file and drops its syntax trees before it returns. A caller on a blocking pool therefore holds one tree at a time.
- `link` numbers the facts of every file and links them.
- `extract` runs both phases. A test checks that `extract` equals `link` over `extract_file`.

**Ids.**

| Prefix | Names |
|---|---|
| `F` | changed file |
| `H` | hunk |
| `S` | changed symbol |
| `E` | link |
| `D` | dependent candidate |

Files are numbered by path, hunks in file order, symbols in file then line order, and links by `(from, to, kind, place)`. The same change always gets the same ids, whatever order its files come in. `EXTRACTOR_VERSION` (1) goes into the analysis cache key.

**Rust symbols (syn 2, with proc-macro2's `span-locations`).**

- What is read: functions, impl blocks and their items, traits and their items, structs and their fields, enums and their variants, constants, statics, type aliases, modules and `macro_rules!` macros.
- Matching: old and new items are matched by container, kind, name and occurrence. Each item is compared by a signature hash and a body hash, computed over comment-blanked, layout-normalised text. A comment or rustfmt edit is therefore not a change, but a string edit is.
- What counts as changed: only an item whose lines a hunk touches.
- Renames: an added and a removed item with the same shape (the item with its name blanked) form one renamed symbol.
- Fields, variants and trait items are reported only when their declaration exists on both sides. An added struct does not list its fields.

**When syn cannot be used.** If a side of a Rust file does not parse, or a side is over `Budget::max_parse_bytes` (512 KiB), a token scanner reads both sides. The scanner works over comment- and string-masked text with brace matching. Its symbols and links are marked `Heuristic`.

**Other languages.** One `Other` symbol per hunk, named from the hunk header and marked `Guess`. Bare token links are made only between a changed-line identifier and the name of a changed symbol in another file. Those names must be at least four characters and not on the stoplist.

**Links.** A reference in a changed region becomes a link only when it resolves, by one of these rules:

- the name is defined in the same file;
- it is imported with `use` from the symbol's package;
- it is written with that package's path;
- it is the only changed symbol with that name in its own package. This gives `Heuristic` confidence, and the name must be at least four characters and not on the stoplist.

Kinds: calls, uses, imports, trait impls, and tests (a test file using a symbol of the code file it covers, `change_map::tested_code_candidates`). References inside macro arguments are read from their tokens.

**Dependents are candidates.**

- Queries are emitted for changed public Rust symbols only: implementers of a changed or removed trait, callers of a function whose signature changed or that was removed or renamed, and consumers of a struct or enum whose fields or variants changed.
- `match_dependents` works over comment- and string-masked text. `impl … Trait for` is structural, a qualified path or an imported name is qualified, and anything else is bare.
- A bare hit is never reported for a short or common name (`new`, `get`, `default`, …).
- `rank_dependents` orders hits by strength, then by name length, then by path.

**Budgets.** Every limit hit is reported in `EvidenceStats`, never silently:

| Limit | Default | When it is hit |
|---|---|---|
| per file | 1 MiB | the file gets fallback symbols |
| syn parse | 512 KiB | the scanner reads the file instead |
| total | 16 MiB | files past it, in path order, get fallback symbols |
| symbols | 5,000 | the tail, in id order, is left out |
| links | 20,000 | the tail, in id order, is left out |

**S2b (later).** TypeScript, JavaScript, Python and Go heuristic extractors, their fixtures and thresholds, their dependent matchers and their test-pairing rows are a separate later step. They are not in this build.

**tree-sitter rule.** Adopt a grammar for a language only if both of these hold:

- the heuristic recall on real-world fixtures (measured in S2b) is below 0.90;
- the grammar costs at most 2 MB of binary, 60 s of build time and 2 GB of peak compile memory.

Outcome: not adopted now. No language besides Rust is extracted yet, and the recall half of the rule is measured with S2b.

## Measurements (2026-10-31, development machine of ADR-0006)

**Binary.**

- The desktop binary does not change in S2: no crate links `gitaverse-code-evidence` yet. `target/release/gitaverse` is 85,292,048 bytes, as built by S1.
- What linking will cost was measured with a throwaway example in the release profile (thin LTO, symbols stripped). A binary that calls `extract` is 2,062,792 bytes; the same binary without the call is 321,784 bytes. That is +1.66 MiB for code-evidence, syn, proc-macro2, the change map and the domain types it uses, within the plan's 2.5 MB. Inside the desktop, which already links serde and the domain, the cost should be lower.

**Build.**

- An incremental release build of the crate takes 5.7 s wall clock with 274 MB peak RSS (`/usr/bin/time -v`, inside the memory-capped scope).
- Every other user of proc-macro2 in the graph is a proc-macro, built for the host (`cargo tree -e normal -i proc-macro2`). So `span-locations` rebuilds no existing crate. It adds target-side builds of four crates: proc-macro2, quote, unicode-ident and syn.
- A clean build of those four was not timed separately, because that needs a second target directory or a `cargo clean` of every proc-macro.

**Memory.** The bench `evidence_memory` (testing.md §9.1) runs each scenario in a fresh child process. The old and new sides are synthetic Rust, with one body line in twenty functions changed.

| Scenario | Peak RSS delta | After drop | Growth over 5 more runs |
|---|---|---|---|
| 512 KiB, syn | 54.8 MB | 52.4 MB | 3.5 MB |
| 1 MiB, scanner | 22.0 MB | 15.6 MB | 4.1 MB |

- Budget: peak at most 96 MB, growth at most 8 MB.
- syn's own tree of 1 MiB of Rust takes 87 MB (98 MB peak while parsing). With the extractor's own data on top, a syn-parsed 1 MiB file would exceed the 96 MB budget. That is why `max_parse_bytes` (512 KiB) sends larger files to the scanner.
- The extractor parses one side at a time, and empties proc-macro2's thread-local source map after each side. Before that change the 1 MiB file peaked at 170 MB.
- "After drop" is reported, not budgeted, and the 8 MB of the plan is not met. glibc keeps freed pages for reuse, on worker threads too (measured), and returning them needs `malloc_trim`, which is `unsafe`. Growth over repeated runs stays small, so nothing accumulates.

**tree-sitter spike.**

- Setup: tree-sitter 0.27.1 and tree-sitter-typescript 0.23.2, added to the crate for the probe and built in the same target directory.
- Cost: +1.44 MiB of binary over the probe above (3,569,968 bytes). The build took 18.3 s wall clock, compiling the grammar's C parser, with 274 MB peak RSS reported by `/usr/bin/time` over the build.
- Revert: the three manifests (`Cargo.toml`, `Cargo.lock` and the crate's `Cargo.toml`) were restored from copies. Their SHA-256 matched the copies taken before the spike, and `git status --porcelain` and `git diff --stat` were identical before and after. `cargo clean --release -p tree-sitter -p tree-sitter-typescript -p tree-sitter-language -p streaming-iterator` removed 18.6 MiB. Free disk was 64.17 GB before and 64.11 GB after.

## Consequences

- Boards B, C and D can cite exact Rust evidence for this repository. Other repositories get at least one guessed symbol per hunk, and every record says how sure it is.
- No C toolchain, grammar pin or extra build memory is needed. Each new language is a separate, measured decision (S2b and the rule above).
- Rust files over 512 KiB lose syn's precision for the scanner's. The result says so: `Heuristic` confidence and the `heuristic` count in `EvidenceStats`.
- The crate stays pure. The caller (`app-analysis`, step S3) reads the files, runs `extract_file` on its blocking pool, and runs the dependent queries over the repository's other files.

## S3: the backend (2026-10-31)

Step S3 adds four crates: `gitaverse-adapter-claude` (`LanguageModelPort` over the Messages API), `gitaverse-adapter-keyring` (`SecretStorePort` over the OS keychain), `gitaverse-app-analysis` (`AnalysisService`) and `gitaverse-api-analysis` (the `analysis` method group). The host wires them in `create_features`.

**API facts.** Checked on 2026-10-31 against Anthropic's reference, as the plan required (S3.0; notes in the session scratchpad):

| Fact | Value used |
|---|---|
| Endpoint and version | `POST /v1/messages`, `anthropic-version: 2026-10-21` |
| Default model | `claude-opus-5-5` (a setting) |
| Thinking | always on; no `thinking` field is ever sent; depth through `output_config.effort`, always set |
| Sampling, prefill | never sent (both are 400s on this version and model) |
| Structured output | `output_config.format` (`json_schema`), combined with `effort` and with `fallbacks` |
| Refusal fallback | `anthropic-beta: server-side-fallback-2026-07-01` with `"fallbacks": "default"` |
| `count_tokens` body | `model`, `system`, `messages`, `output_config`; no `max_tokens`, no `fallbacks`, no beta header |
| Minimum cacheable prefix | 512 tokens on the default model |
| Prices | $4 / $20 per MTok in / out, cache reads $0.20, cache writes 1.25 × input (5-minute entries) |
| Output caps | non-streaming, effort-scaled: 8,000 / 16,000 / 24,000 / 32,000 / 32,000 tokens (low to max) |

**Egress and consent.**

- Nothing touches the network before the user confirms. `prepare` and `preview` are local: the estimate is bytes ÷ 3.5 for the input and 3,000 up to the effort's cap for the output (thinking counts toward the cap). A test proves neither calls the model, `count_tokens` included.
- The prompt that was previewed is the prompt that is sent. `prepare` renders and scans it and keeps it under a plan id; `run` sends exactly that prompt, or a pruned version of it (see below) that is scanned again.
- Consent is per repository, recorded in `analysis-consent/<repoKey>` (prompt version, model, effort, bytes and a hashed path set; never a path in clear). It is asked the first time, and again when the prompt version, model or effort changes, when the prompt is more than twice the consented bytes, when the upper cost estimate exceeds `analysis.confirmAboveUsd` (default $0.50; an unknown price always asks), or when `analysis.alwaysConfirm` is on. Paths outside the consented set are counted for the dialog.
- `analysis.enabled` is the global switch; its repository override is the per-repository switch. Turning it off sends `analysis.cacheOffer`.

**Exclusions.** Binary, ignored (`git check-ignore --no-index`, so a force-added ignored file is still excluded; a failing check fails closed), secret-path (`.env`, `*.pem`, `id_*`, `*credentials*`, ...), secret-content and submodule files are never sent and cannot be overridden. Lock files and minified output (generated), diffs over 256 KiB (too large) and files the user leaves out can be overridden. A content hit records the rule and the line, never the text. The dependent search applies the same path filters before reading a file and skips any file with a credential-looking line.

**Secret choke point.** After the whole prompt is rendered, one scan runs over every repository text outside the hunk bodies (commit message, paths, section headers, symbol signatures, dependent labels) and over the whole rendered text. Any hit fails closed: nothing is sent, and the error names the source and the rule, never the text. A hit inside a hunk body cannot happen (its file was excluded), so it fails closed too. The rules are token shapes (Anthropic, AWS, GitHub, GitLab, Slack, private-key blocks) and quoted credential assignments with obvious placeholders skipped. A precision test runs them over this repository's `.rs` and `.md` files against a checked-in allowlist of fixtures.

**Trust model.** The call has no tools and the UI renders plain text, so prompt injection cannot send data anywhere or run anything. It can only change what the result says: a falsified verdict, an omitted deletion or an uncovered hunk. The mitigations:

- The diff is fenced as untrusted data with a random id (`gv-` and 32 hex digits, replaced if the payload contains it); every repository text outside the hunk bodies is JSON-escaped, and every hunk line starts with ` `, `+`, `-` or `\`.
- Every claim must cite ids of the request, of the kind it needs (a gained item an added symbol or file, a lost item a removed or renamed symbol, a deleted file or a pure deletion, a chain step a link that continues the previous one, a tour step lines inside its hunk). Anything else is dropped and counted; parsing is item by item, so one bad item never drops a board.
- The hunks no tour step covers and the public symbols the change removed or renamed are listed from the evidence, never by the model.
- The model's risk call is kept only as an "AI opinion", next to deterministic signals (removed public symbols, uncovered hunks, the share of approximate evidence, dependent candidates).

**Keychain or refuse.** The key comes from `ANTHROPIC_API_KEY` (through `EnvPort`), then from the keychain (`gitaverse` / `anthropic-api-key`). `KeyringSecretStore` uses keyring 3.6.3: the Secret Service over the pure-Rust zbus stack on Linux (no libdbus, no OpenSSL, no vendored C), the Keychain on macOS and the Credential Manager on Windows (both untested in this build). It probes once, lazily; without a keychain it reports `Unavailable` and storing is refused, never written in plain text or to a git credential helper. Tests inject keyring's mock builder per instance; the process-global builder is never set. zbus 4 brings `async-trait` transitively; the crate-graph check only bans it as a direct dependency (GPUI's zbus already uses it). Dependency audit on Linux (`cargo tree -e normal --target x86_64-unknown-linux-gnu`): 249 lines, no `-sys` crate besides `linux-raw-sys` (pure Rust syscall bindings, already in the graph through rustix), every licence MIT, Apache-2.0 or both, apart from `subtle` (BSD-3-Clause), `foldhash` (Zlib) and `zerocopy` (BSD-2-Clause OR Apache-2.0 OR MIT), all three already in `Cargo.lock` through GPUI. keyring 3 uses zbus 4.4 while GPUI's accessibility stack uses zbus 5.19, so two zbus versions are built; keyring 4 (its zbus-5 Secret Service store) would share GPUI's and is the follow-up if the binary delta matters. The lock file also lists `libdbus-sys`, `dbus` and `dbus-secret-service` (keyring's optional sync backend), but `cargo tree --target all -i libdbus-sys` shows nothing builds them.

**The key stays in the app.** It crosses the API as a `Secret` (`ApiKeyParam`: `Debug` prints `***`, a malformed value produces a fixed message, the server never logs parameters). `ANTHROPIC_API_KEY` and `ANTHROPIC_AUTH_TOKEN` never reach a child process: git children already get an allowlisted environment, and the git command builder refuses them as extras; the OS process spawner removes them from every spec, the pty adapter removes them after merging the extras (an allowlist would break user shells, so this is a deliberate removal list), and the desktop's external terminal launch removes them. Tests set sentinels only in the spec under test.

**Redirects and base URL.** The client sends `follow_redirects: false`, and any 3xx answer is an error, so `x-api-key` cannot reach another host; a loopback test with two servers proves the second one receives nothing. The base URL is `https://api.anthropic.com`, set by the host. There is no setting for it, `ANTHROPIC_BASE_URL` is ignored, and plain http is accepted only for loopback test servers.

**Billing rules.**

- 429, 5xx (529 included) and a connection refused before anything was sent are retried with exponential backoff (1 s doubling to 30 s), honouring `retry-after` (seconds or an HTTP date, capped at 60 s), up to 4 attempts. 400, 401, 403, 404 and 413 are never retried.
- A timeout (600 s) or a connection lost after sending is never retried automatically: the error carries `maybeCharged: true`.
- One run per change at a time: a second `run` of the same change while one is in flight returns `already_running` without any request.
- A cut-off answer (`max_tokens`) is never parsed or cached; its real cost is reported and a lower effort is offered. A refusal reports its category and cost.
- Every cost is an estimate; a model missing from the price table (a fallback model included) shows an unknown cost.
- Over `analysis.maxInputTokens` (by the API's own count, after consent), files are left out in this order: docs, tests, then the largest, at most 4 rounds; ids of the remaining evidence keep their numbers and each left-out file is reported.

**Cache.** Results live under `analysis/` of the document store: one entry per result, an LRU index, commit pointers (oid → result, at most 500 per repository, so a commit's result is found with no git work), working-copy pointers keyed by the UI's probe, and marks. Limits: 32 MiB in total, 2 MiB per entry, 200 entries; eviction uses the new `DocumentStorePort::remove`. The file store now writes every document `0600` on Unix. The entries are plain text derived from source; clearing the cache deletes every document under `analysis/` (consent records stay). The key hashes the repository, the change (the commit oid, or the rendered payload for working-copy changes), the model, the effort, the prompt, extractor and exclusion-rule versions, the layer map's fingerprint, the exclusions and the input limit.

**Deviations from the plan.**

- The consent record lives in its own document (`analysis-consent/<repoKey>`), not in app-state: app-state documents have a fixed schema per key, and the record has no UI state in it. `app-analysis` therefore depends on `app-session` and `app-settings` only.
- There is no `sensitive_params` flag on method registration: the API server never logs parameters (checked), and `ApiKeyParam` cannot produce an error that repeats its value.
- `FeatureOverrides` gains `language_model` and `secret_store` but no `for_tests()` constructor: the host may not depend on the test crates, and the defaults are inert until used (`ClaudeClient` sends nothing until called, `KeyringSecretStore::new` probes nothing). Host tests that run an analysis pass scripted fakes; `check-test-egress` keeps tests off the real client and the keychain.
- Working-copy pointers are keyed by the probe the UI passes to `prepare` (index tree and status hash), so `analysis.cached.wip` needs no diff.
- `git check-ignore` refuses `--literal-pathspecs`, so the git command builder leaves that switch out for `check-ignore`.

## S3: smoke test

Open. The manual example `crates/gitaverse-adapter-claude/examples/smoke.rs` sends one charged request (the real schema, effort `high`, `max_tokens` 32,000, fallback on) and prints the status, the stop reason, the usage and the input count. Agents never run it; the user does. Its outcome decides three things, recorded here when known: whether the combined schema is accepted or must be split per board, whether `cache_control` on the stable prefix pays off, and whether a 32k non-streaming request is accepted (if not, step S5 adds streaming before the UI ships).

## S4: the boards, consent and settings (2026-10-31)

The UI follows the decision as planned: boards B, C and D are tabs of the bottom pane (`gitaverse-ui-diff`), the consent and settings dialogs are in `gitaverse-ui-overlays`, the view records and their pure functions in `gitaverse-ui-model` (`analysis`), and `gitaverse-ui-repo` maps the API's records into them. The smoke test above is still open; the UI ships non-streaming as decided (D4) and needs no change if S5 adds streaming behind the same `analysis.run`.

Where S4 differs from the plan, and why:

- **The key's draft** lives only in the settings dialog's masked GPUI Kit field. A zeroising buffer is not possible without `unsafe`, because the input keeps its own text buffer; instead Save (and Clear) hand the key to the store as a `Secret` and empty the field at once, so the draft never reaches the state, undo, the tab slice or a log, and the field exposes no accessible value (`check-a11y`'s `Expect::NoValue`).
- **"Retry at lower effort"** lowers the saved `analysis.effort` one level (said in a toast) and analyses again, which asks for consent again (effort changed): `analysis.prepare` takes no per-run effort.
- **The tour's `[` and `]`** (also `p` and `n`) are handled by the focused tour, which stops them; they are not window actions, so they are not rebindable yet. There is still no Alt+Left or Alt+Right.
- **The ledger** is one list that reports its size but is not virtualised: the prompt caps the model's items at 40, and at most 200 removed public symbols are listed (the rest are counted). The impact list, the consent dialog's files and the prompt preview are virtualised.
- **The working-copy probe** is a 64-bit hash of the status list and the line counts the store already holds (no diff, no file read). An edit that keeps every path, status and count is not noticed by the lookup on opening a board; Analyse still prepares exactly, and the core's cache key covers the content.
- **The panic hook**: the app had none; `gitaverse-desktop` now installs one that prints the panic's location and its message through the kernel's `redact`.

## The Claude Code backend (2026-11-02)

**Decision (the user's).** "Analyse with Claude" runs through the Claude Code CLI in headless mode (`claude -p`) with the user's existing Claude Code login, instead of an API key. It is a second `LanguageModelPort` implementation and the default backend. The Messages API with a key stays, selectable in the settings.

**CLI facts.** Checked on Claude Code 2.1.316 on the development machine:

| Fact | Value used |
|---|---|
| Output | `--output-format json` prints one result object; the answer is in `structured_output` (not `result`), and structured output takes two turns |
| Login | `--bare` skips the OAuth login ("Not logged in · Please run /login"), so it is never passed |
| System prompt | `--system-prompt <text>` only; there is no `--system-prompt-file` |
| Locking down | `--tools ""` (no tools), `--strict-mcp-config` (no MCP servers), `--setting-sources ""` (no user, project or local settings), `--no-session-persistence` |
| Spend | `--max-budget-usd`, `--max-turns`, `--effort`, `--model` |
| Status | `claude --version`; `claude auth status --json` (`loggedIn`, `authMethod`; exit 1 when logged out) |
| Command line | Linux caps one argument at 128 KiB (`MAX_ARG_STRLEN`); Windows caps a whole command line at 32 Ki UTF-16 units |

**Where the code lives.** A module of `gitaverse-adapter-claude` (`cli`, `cli_errors`), not a new crate. Both backends implement the same port for the same feature and share the charged-failure detail (`maybeCharged`); the module needs no new workspace edge (`ProcessSpawnerPort`, `EnvPort` and `ClockPort` are ports), only `futures-lite` as a normal dependency to read the child's output streams. The crate-graph row of `gitaverse-adapter-claude` records it.

**The adapter (`ClaudeCodeCli`).**

- It spawns `claude` through `ProcessSpawnerPort`; no app code touches `std::process`.
- Every run passes `-p --output-format json --tools "" --strict-mcp-config --setting-sources "" --no-session-persistence --model <analysis.model> --effort <analysis.effort> --max-budget-usd <cap> --max-turns 4 --system-prompt <rules and boards> --json-schema <schema>`, and sets `CLAUDE_CODE_MAX_OUTPUT_TOKENS` to the effort's output cap (the API backend's `max_tokens`). Four turns: the two of structured output and room for one schema retry.
- The prompt (the fenced data and the final instruction) goes on stdin. Only the fixed system prompt (about 3 KiB) and the schema (about 8 KiB) are on the command line; `check_args` refuses any argument of 128 KiB or more and a command line of 32 KiB or more before spawning, and a host test checks the real texts stay under 24 KiB.
- The child runs in a fresh `0700` directory under the temporary directory, deleted when the run ends however it ends, so no repository `CLAUDE.md` or project settings apply.
- `claude` is looked up on the user's `PATH`, then in `~/.local/bin` and `~/.claude/local` (the installers' directories): the child's `PATH` is that list, and the OS spawner resolves the program on it. Not found is `claude.cli.notFound` ("Claude Code CLI not found" with install guidance).
- The environment is the host's, minus `ANTHROPIC_API_KEY` and `ANTHROPIC_AUTH_TOKEN` (removed by the adapter and again by the OS spawner), so the CLI always uses its own login and never a stray key.
- The result: `is_error` or a non-`success` subtype is an error; a "Not logged in" or `/login` message, or an API status of 401 or 403, is `not_logged_in` ("Run `claude` and log in"); `error_max_budget_usd` is `over_budget`; `error_max_turns` is `max_turns`; other API statuses map like the HTTP backend's (404 model, 400/413/422 refused, 429 limit, others a service error). On success, `stop_reason` maps as the API's (`max_tokens` cut off, `refusal` declined with its category, `end_turn` and `tool_use` complete); a missing `structured_output` becomes `Other { no_structured_output }`, which the service reports as `bad_answer`. The served model is the requested one when `modelUsage` lists it, else the costliest listed.
- The cost is `total_cost_usd`, reported as `ModelResponse::reported_cost_micro_usd` and shown as "reported by Claude Code (may be covered by your subscription)"; the tokens come from `usage`.
- Cancel kills the process tree (through the spawner's cancellation); a deadline of 600 s does the same and reports a timeout. Both are `maybeCharged`. Nothing is retried automatically.
- `status()` (a new defaulted `LanguageModelPort` method, `BackendStatus`) runs `claude --version` and `claude auth status --json`, never a prompt. It keeps the auth method, never the account's e-mail or organisation.

**The service.**

- `analysis.backend` (`claude-code`, the default, or `api-key`; profile scope) picks the port: `AnalysisDeps::claude_code` or `AnalysisDeps::model`.
- The Claude Code backend needs no key: `prepare` and `run` never touch the keychain (`AnalysisPlan::key` is `None`), and no `no_key` error exists for it.
- There is no `count_tokens`: the counting phase is skipped, the local estimate (bytes ÷ 3.5) is used for the input limit and its pruning, and the result has no exact count. The estimate prices the CLI's two turns: the input once as a cache write (1.25×) and once as a cache read (0.1×).
- The spending cap (`AnalysisPlan::budget_usd`, `ModelRequest::max_budget_micro_usd`) is derived from `analysis.confirmAboveUsd`: the threshold itself when the upper estimate is within it (the user was not asked about cost), else the confirmed upper estimate × 1.25; with an unknown price, the threshold or $1, whichever is higher. The HTTP backend ignores it.
- The CLI's own states become analysis reasons the UI acts on: `cli_not_found` and `cli_not_logged_in`. A paid answer that cannot be used (`bad_answer`) now carries its usage and cost on both backends.
- A plan prepared for one backend is not sent by the other: a changed `analysis.backend` between `prepare` and `run` is `plan_expired`.

**Cache and consent.** The cache key includes the backend, so a result of one backend never stands in for the other's; results carry `backend` and `costReported` (entries cached before this change read as `api-key`). A commit's pointer still names its latest result, of either backend, and the boards say which backend answered. The consent record names the backend (older records read as `api-key`), and switching asks again (`BackendChanged`).

**API and UI.** New method `analysis.cli.status` (`BackendStatus`). The settings dialog shows the backend choice; for Claude Code, the CLI's status (found or not, version, logged in), checked when the dialog opens and on "Check" only; the API key field only for `api-key`. The consent dialog's first fact says how the prompt is sent (and the cap); its cost reads "(local estimate)" for Claude Code. The footer says which backend answered and labels the cost. New status cards: "Claude Code CLI not found" and "Log in to Claude Code", with "Try again" and the settings.

**Not applicable to the CLI.** `analysis.allowFallback` (the API's server-side refusal fallback) and `cache_control` on the stable prefix are the HTTP backend's; the CLI manages its own prompt caching.

**Tests.** No test runs the real `claude` or the network. `tests/cli_int.rs` runs `ClaudeCodeCli` over the real OS spawner with a fake `claude` (a shell script in a temporary directory on an injected search path) that records its argv, working directory, stdin and credential variables and prints canned JSON: success, `is_error`, not logged in, a missing `structured_output`, a nonzero exit, a timeout, cancel, the stripped key and token, an oversized argument, no `--bare`, the status probe and a missing program. `cargo xtask check-test-egress` now also fails on `ClaudeCodeCli::new` in test code (it searches the real `PATH`), on `ClaudeCodeCli` over the real spawner without an injected `search_path`, on `Command::new("claude")`, and on a test that overrides the core's `features.language_model` but not `features.claude_code`.

**Smoke test.** Open. The manual example `crates/gitaverse-host/examples/smoke_cli.rs` boots a real core with a throwaway app data directory and runs one analysis of a commit through the user's `claude` (`GITAVERSE_SMOKE=1 cargo run -p gitaverse-host --example smoke_cli -- <repo> <commit> [effort]`), printing the plan, the validated boards, the drop counts, the usage and the reported cost. Agents never run it. Still to confirm with it: that `CLAUDE_CODE_MAX_OUTPUT_TOKENS` and `--max-turns 4` are accepted with structured output, that the combined schema is accepted through `--json-schema`, and how close the cost estimate comes to `total_cost_usd`.
