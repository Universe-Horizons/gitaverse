# Round 2 report — headless core

> **Archived:** this records how Gitaverse was planned and built during 2026. It is kept for history and is no longer kept up to date.

Final audit of Round 2 (Waves 8–12, modules M-25 to M-50) of the [implementation plan](../management/implementation-plan.md). Written by the lead auditor on 2026-10-21. The [Round 1 report](round-1-report.md) has the same structure.

**Verdict: Round 2 is complete.** The 0.3 (remotes), 0.4 (rewrite and conflicts), 0.5 (hosting integrations) and 0.6 (productivity) core milestones are met on Linux with git 2.43. The 1.0 backend modules M-49 and M-50 are done too. M-51 (`adapter-gix`) is deferred, as the plan allows. Every pipeline gate passes on a clean build, and all 26 modules are implemented, approved in an Opus review and wired into `createCore()`. Everything built is backend logic: there is no UI code and no Electron dependency. This audit fixed two defects (§6).

The biggest open risks are:

- the Round 2 port types still live outside `@gitaverse/ports`, so the engine record and the composite engine do not know about remotes or rewrites (§7, item 1);
- there is still no OS × git-version matrix evidence: Windows and macOS paths for askpass, pty, bundled git and credentials were exercised only through unit-test seams (§7, item 2);
- there is no secure default store for hosting tokens: it is the user's git credential helpers, which may be the plaintext `store` helper (§7, item 3).

## 1. What was built

Round 2 adds 13 workspace packages (29 in total) and 11 module directories inside existing packages. Layers follow [ADR-0002](../management/decisions/0002-core-architecture.md) and its 2026-10-21 amendment.

- **0.3 remotes (Wave 8):**
  - `git-cli-engine/src/remote` (M-25): `RemotePort` for remote CRUD, `ls-remote`, fetch, push (force-with-lease, upstream, tags, delete) and clone (depth, since, single branch, blobless, sparse cone, recursive). Also a progress parser, the `AskpassBridge` (private socket or pipe plus a helper script and a session token), a network watchdog, kill-class cancellation with an `index.lock` cleanup policy, and LFS detection.
  - `adapter-credentials` (M-26): `CredentialStorePort` over `git credential fill/approve/reject`, an in-memory session store, remembered hosts with `forgetAll`, and `SshKeyService` (list keys, `ssh-keygen`, agent detection, Pageant/OpenSSH on Windows).
  - `application/src/remote` (M-27): remote, fetch, pull (ff-only, merge, rebase with autostash), push (upstream prompt, lease suggestion), clone, proxy and LFS services; `AutoFetchScheduler`; the credential request flow; commit-and-push as a composite command.
  - `api-remote` (M-28): method group plus the `credential.request` event and response.
- **0.4 rewrite (Wave 9):**
  - `git-cli-engine/src/rewrite` (M-29): merge (ff, no-ff, squash, `merge-tree` preview), rebase (onto, range, `--rebase-merges`, `--root`, autostash, interactive through sequence-editor and editor bridges), cherry-pick, sequencer, conflict stages and resolution, external mergetool launch without a shell.
  - `domain/src/conflicts` (M-30): conflict-marker parser for merge, diff3 and zdiff3; chunk model; quick-resolve operations; result assembly and validation.
  - `application/src/rewrite` (M-31): merge, rebase with `RebasePlan`, cherry-pick, conflict, operation-state, conflict-prevention, squash-merge and gitflow services; rewrite undo.
  - `api-rewrite` (M-32): method group plus the in-progress operation banner events.
- **0.5 hosting (Wave 10):**
  - `application/src/integrations` (M-33): provider registry, multi-account service, remote matcher, OAuth (PKCE loopback and device flow), pull requests (including checkout into a worktree), issues, branch from issue, default tracker, PR/CI decorations, token storage through `CredentialStorePort`, circuit breaker.
  - `adapter-hosting-{github, gitlab, bitbucket-cloud, bitbucket-dc, azure, gitea}` (M-34 to M-39): one `HostingProviderPort` each over `HttpClientPort`, with pagination, rate limits, self-hosted base URLs, PAT and OAuth. The token is sent only to the configured API origin; redirects are refused or kept to the same origin.
  - `api-hosting` (M-40): method group plus OAuth flow events.
- **0.6 productivity (Wave 11):**
  - `git-cli-engine/src/blame` (M-41): incremental `blame --porcelain` parser, rename following, cache by revision and path.
  - `application`: `search` (M-42, fuzzy index over branches, files, commands, repositories and settings), `settings` (M-43, settings, profiles, external tool presets, editor detection, notifications), `workspaces` (M-44, groups, workspace inbox, WIP view), `files` (M-45, read and write inside the worktree with encoding and EOL preserved, path-escape protection), `terminal` (M-47, per-worktree terminal sessions).
  - `adapter-pty` (M-46): `PtyPort` over node-pty with an environment allowlist.
  - `api-productivity` (M-48): method group for all of the above.
- **1.0 backend (Wave 12):** `application/src/maintenance` (M-49: `maintenance run`, `gc`, commit-graph, diagnostics export) and `adapter-git-bundled` (M-50: bundled-git locator with a system-git toggle).
- **Integration (lead):** `host-node/src/features.ts` builds every Round 2 engine, adapter, service and method group; `createCore()` serves them after the Round 1 groups. Its other parts:
  - `maintenance-methods.ts` serves `maintenance.*` and `diagnostics.export`;
  - `methods.ts` exports the typed `HostMethods` / `HostEvents` client surface;
  - all handlers share one `CommandRegistry`, so Round 2 commands are journaled like local ones;
  - closing a repository unregisters auto-fetch, forgets PR decorations and author groups, and closes its terminals.

## 2. Modules

Implementers: Opus for the six high-complexity modules, Sonnet for the other 20. Every module was reviewed by Opus. No other model was used.

- **Tests** are the counts from each module's approved review: unit (`U`, which includes type, golden and contract tests), integration and e2e (`I`), and property test files (`P`).
- **Coverage** is lines / branches from this audit's merged `npm run coverage` run (unit and integration together, barrels excluded), over the module's directory or package.

| Module | Directory | Implementer | Reviewer | Status | U | I | P | Coverage % (L / B) |
|---|---|---|---|---|---:|---:|---:|---|
| M-25 git-cli-remote-engine | `git-cli-engine/src/remote` | Opus | Opus | Done | 174 | 39 | 1 | 99.14 / 96.50 |
| M-26 adapter-credentials | `adapter-credentials/src` | Sonnet | Opus | Done | 219 | 39 | 5 | 97.25 / 93.87 |
| M-27 remote-services | `application/src/remote` | Opus | Opus | Done | 320 | 33 | 5 | 99.16 / 97.72 |
| M-28 api-remote | `api-remote/src` | Sonnet | Opus | Done | 158 | 62 | 2 | 100.00 / 99.30 |
| M-29 git-cli-rewrite-engine | `git-cli-engine/src/rewrite` | Opus | Opus | Done | 234 | 138 | 8 | 99.70 / 98.72 |
| M-30 conflict-model | `domain/src/conflicts` | Opus | Opus | Done | 131 | 23 | 7 | 99.60 / 99.23 |
| M-31 rewrite-services | `application/src/rewrite` | Opus | Opus | Done | 166 | 68 | 7 | 99.11 / 95.11 |
| M-32 api-rewrite | `api-rewrite/src` | Sonnet | Opus | Done | 117 | 34 | 5 | 99.80 / 96.40 |
| M-33 integration-core | `application/src/integrations` | Opus | Opus | Done | 287 | 9 | 8 | 99.73 / 96.61 |
| M-34 adapter-hosting-github | `adapter-hosting-github/src` | Sonnet | Opus | Done | 290 | 70 | 5 | 99.42 / 97.33 |
| M-35 adapter-hosting-gitlab | `adapter-hosting-gitlab/src` | Sonnet | Opus | Done (backoff fixed in audit) | 177 | 58 | 11 | 99.65 / 97.41 |
| M-36 adapter-hosting-bitbucket-cloud | `adapter-hosting-bitbucket-cloud/src` | Sonnet | Opus | Done | 194 | 27 | 5 | 98.69 / 94.39 |
| M-37 adapter-hosting-bitbucket-dc | `adapter-hosting-bitbucket-dc/src` | Sonnet | Opus | Done | 191 | 21 | 7 | 98.44 / 94.52 |
| M-38 adapter-hosting-azure | `adapter-hosting-azure/src` | Sonnet | Opus | Done | 384 | 42 | 12 | 98.41 / 92.41 |
| M-39 adapter-hosting-gitea | `adapter-hosting-gitea/src` | Sonnet | Opus | Done | 213 | 29 | 18 | 98.86 / 93.36 |
| M-40 api-hosting | `api-hosting/src` | Sonnet | Opus | Done | 165 | 30 | 12 | 99.85 / 99.60 |
| M-41 blame | `git-cli-engine/src/blame` | Sonnet | Opus | Done | 120 | 71 | 5 | 99.61 / 98.68 |
| M-42 search-index | `application/src/search` | Sonnet | Opus | Done | 126 | 9 | 11 | 99.73 / 96.66 |
| M-43 settings-profiles | `application/src/settings` | Sonnet | Opus | Done | 457 | 12 | 12 | 99.55 / 95.00 |
| M-44 workspaces | `application/src/workspaces` | Sonnet | Opus | Done | 102 | 11 | 4 | 96.74 / 94.89 |
| M-45 working-files | `application/src/files` | Sonnet | Opus | Done | 145 | 42 | 9 | 100.00 / 97.04 |
| M-46 adapter-pty | `adapter-pty/src` | Sonnet | Opus | Done | 50 | 8 | 1 | 99.49 / 97.48 |
| M-47 terminal-service | `application/src/terminal` | Sonnet | Opus | Done | 71 | 0 | 3 | 100.00 / 98.17 |
| M-48 api-productivity | `api-productivity/src` | Sonnet | Opus | Done | 181 | 43 | 16 | 99.49 / 99.34 |
| M-49 maintenance-diagnostics | `application/src/maintenance` | Sonnet | Opus | Done | 115 | 20 | 7 | 99.66 / 96.56 |
| M-50 adapter-git-bundled | `adapter-git-bundled/src` | Sonnet | Opus | Done | 19 | 4 | 1 | 100.00 / 100.00 |
| M-51 adapter-gix | `adapter-gix` | — | — | Deferred (§8) | — | — | — | — |
| Prepare (lead) | watcher, env, shared test engine | Opus (lead) | — | Done | — | — | — | `adapter-node/src/watch` 98.34 / 98.15 |
| Integration (lead) | `host-node/src` | Opus (lead) | Opus (this audit) | Done | 13 new | 46 new e2e | — | host-node 94.72 / 93.96 |

M-35's unit count includes the test added in this audit. M-25 gained one unit, one property and one integration case in this audit (§6).

**Per package, lines / branches.** All configured thresholds are met.

| Package | L / B | Package | L / B |
|---|---|---|---|
| adapter-credentials | 97.25 / 93.87 | api-rewrite | 99.80 / 96.40 |
| adapter-git-bundled | 100 / 100 | application | 99.24 / 96.20 |
| adapter-gpg | 99.60 / 95.96 | application-testing | 98.61 / 95.97 |
| adapter-hosting-azure | 98.41 / 92.41 | domain | 99.92 / 97.06 |
| adapter-hosting-bitbucket-cloud | 98.69 / 94.39 | git-cli-engine | 99.61 / 98.28 |
| adapter-hosting-bitbucket-dc | 98.44 / 94.52 | git-cli-exec | 99.35 / 96.52 |
| adapter-hosting-gitea | 98.86 / 93.36 | git-cli-parsers | 100 / 97.08 |
| adapter-hosting-github | 99.42 / 97.33 | git-fixtures | 99.72 / 95.51 |
| adapter-hosting-gitlab | 99.65 / 97.41 | host-node | 94.72 / 93.96 |
| adapter-node | 97.32 / 96.68 | kernel | 100 / 99.39 |
| adapter-pty | 99.49 / 97.48 | ports | 100 / 100 |
| api | 99.78 / 95.20 | testing | 99.49 / 97.47 |
| api-hosting | 99.85 / 99.60 | tooling | 100 / 94.64 |
| api-local | 99.35 / 97.23 | | |
| api-productivity | 99.49 / 99.34 | | |
| api-remote | 100 / 99.30 | | |

## 3. Pipeline results (final audit run, 2026-10-21)

The run started from `npm run clean`, so nothing relied on an earlier build. Node 22.23, Linux, git 2.43.0, with the isolated git environment from `@gitaverse/git-fixtures`. The test commands ran with this audit's fixes in place. `check` was run again after the fixes, because the first `lint` step caught an import-order slip in a file edited during the run.

| Command | Result |
|---|---|
| `npm run clean` | exit 0 |
| `npm run check` (build, typecheck, lint, format, depcruise, traceability) | exit 0. depcruise: no violations (1,439 modules, 7,025 dependencies). Traceability: 137 features, 0 without an owner row |
| `npm test` | 475 files, 9,904 passed |
| `npm run test:int` | 105 files, 2,124 passed, 4 skipped (platform-gated) |
| `npm run coverage` (everything) | 580 files, 12,028 passed, 4 skipped. 99.19 % statements and lines, 96.40 % branches, 99.48 % functions; all thresholds met |

Round 1 closed at 300 files and 6,110 tests. Round 2 nearly doubles that: 280 more files and 5,918 more tests. The 46 host-node e2e tests passed in all three integration-step runs and in this audit's run.

**No real network in tests.** All six hosting adapters are tested through undici `MockAgent` with network connections disabled, through `HttpClientPort` fakes, or against local HTTP servers on 127.0.0.1. The host-node hosting e2e uses `github.com` and `gitlab.com` remote URLs only for matching; every request goes to the mocked network, and auto-fetch is not configured there. Remotes are tested with local bare repositories, a smart-HTTP `git http-backend` server and `git daemon`, all bound to 127.0.0.1. Tokens are obviously fake (`fake-…`), and the e2e suites scan the isolated HOME, app data, events and logs for them.

## 4. Mutation testing

Stryker 8 with the vitest runner, unit projects only, run at the integration step. These are lower bounds: integration tests with real git per mutant did not fit the time budget. The HTML reports were in `reports/mutation-r2/`, which `npm run clean` deletes, so re-run Stryker to see them.

| Scope | Score | Mutants | Time |
|---|---|---|---|
| M-30 conflict model, production files | **95.06 %** | 587 | 7 min |
| Rewrite core logic, combined | **84.03 %** | 2,048 | 11.7 min |
| ↳ git-cli-engine `rewrite/todo.ts` | 87.61 % | | |
| ↳ application `rewrite/plan.ts` | 86.48 % | | |
| ↳ git-cli-engine `rewrite/parse.ts` | 80.59 % | | |
| ↳ git-cli-engine `rewrite/sequencer.ts` | 80.00 % | | |
| ↳ application `rewrite/services/rebase.ts` | 79.14 % | | |

All scores are above the plan's 75 % break threshold. Not mutated in Round 2: the remote engine and services, credentials, integrations, the hosting adapters, the productivity modules, and the rest of `rewrite` (merge, conflicts, mergetool, bridge and the other services).

## 5. Deviations from the design

Each of these is documented at its source. `architecture.md` §4, §12 and §14 now record items 1, 2 and 6.

1. **Port extension step not done.** The plan asked the lead to add each wave's ports to `@gitaverse/ports` before the wave. Instead, the port types live with their first implementer:
   - `RemotePort` in `git-cli-engine/src/remote/types.ts`;
   - the merge, rebase, cherry-pick, sequencer, conflict and mergetool ports in `git-cli-engine/src/rewrite/types.ts`;
   - `BlamePort` in `git-cli-engine/src/blame`;
   - `CredentialStorePort` in `adapter-credentials`;
   - `PtyPort` in `adapter-pty`;
   - `HostingProviderPort` and its contract suite in `application/src/integrations/ports.ts`.

   The application declares structurally identical ports of its own, and typecheck confirms the engines satisfy them. `GitEngine` and `createCompositeEngine` have no remote or rewrite members, so `createCore` passes those engines to the services directly.
2. **Vendored hosting types.** Adapters may not import `application`, so each hosting adapter keeps a copy of the hosting port types and the provider contract suite, pinned by a drift test.
3. **Command kinds.** The Round 2 command kinds (remote, rewrite, `file.write`, maintenance) are not in the closed `commandKinds` list or the `undoGuarantees` table. Their handlers register with a documented `as unknown as CommandSpec` cast.
4. **Duplicated helpers.** `workspaces/internal/doc-slot.ts` and `errors.ts` are copies of the settings internals, because a module may not import another module's `internal/`.
5. **LFS.** `lfs` is not in the git-cli-exec subcommand allowlist. LFS support is detection (`lfsStatus`), `filtering` progress and `lfsSkipSmudge`. LFS install, pull and prune, and the maintenance `lfs-prune` task, are reported as unsupported.
6. **Maintenance API.** `maintenance.*` and `diagnostics.export` are served by `host-node/src/maintenance-methods.ts`, because no API package owns M-49.
7. **OAuth loopback.** There is no Node loopback listener, so `createCore` serves the device flow and token sign-in only, unless the host passes `features.loopback`. No OAuth client ids are configured by default.
8. **Test rigs.** The rewrite and blame test rigs now get the real engine from `application-testing` (`realRewriteEngine()`, `realBlame()`), as the local stack already did. `host-node/src/__fixtures__/http-git-server.ts` is a copy of api-remote's fixture, because host-node cannot import it.

## 6. Fixes made during this audit

| File | Fix | Test |
|---|---|---|
| `kernel/src/secret.ts`, `git-cli-engine/src/remote/internal/validate.ts` | `redact()` treated a bare SSH login as a credential, so the builder refused `ssh://git@host/x` and the remote engine refused it up front with `urlUserinfo`. That blocked adding or cloning any `ssh://` URL, which is the only form that can carry a custom port: Bitbucket Data Center's default is `ssh://git@host:7999/…`. `redact()` now keeps the bare user name of `ssh://`, `git+ssh://` and `ssh+git://` URLs. A `user:password` pair is still redacted, and so is every other scheme's userinfo, since hosts accept a token as the HTTPS user name. `checkUrl` accepts the same SSH form. | 7 new rows in `secret.test.ts`; new cases in `validate.test.ts`; a new property in `remote.prop.test.ts`; a new integration case in `remote-engine.int.test.ts` (adds `ssh://git@…:7999/…` through real git, reads it back unredacted, refuses `ssh://git:pw@…`) |
| `adapter-hosting-gitlab/src/client.ts` | `#retryWait` used `#backoff(1)` for every 502/503/504 retry, so the backoff never grew between attempts. It now passes the attempt number, as the network-error path already did. | new case in `client.test.ts`: waits of 100, 200 and 400 ms between attempts |
| `docs/management/implementation-plan.md` | M-30 row: "resolve-all-ours == theirs file" is now "== ours file", matching `plan.json` and the tests. | — |

**Checked, with nothing to fix:**

- **Boundaries:** depcruise and ESLint boundaries are clean. No package depends on Electron or a UI library. The only runtime npm dependencies are `@parcel/watcher`, `pino` and `undici` (adapter-node), `node-pty` (adapter-pty), `zod` (application and the api packages), `commander` (host-node) and `fast-check` (the `testing` package). No `node:*` import appears in kernel, domain, ports, application or git-cli-parsers, and no `console.*` in production code. `process.env` is read only where allowed, plus the askpass helper script text.
- **git-cli-remote-engine:** URLs are refused when they start with `-`, contain control characters or use the `ext::` or `fd::` transports. Refspecs and remote names are validated. Askpass answers travel only over a private 0700 socket or a named pipe, checked with a constant-time token comparison, and never through argv, the environment or logs. A killed fetch leaves a valid repository.
- **adapter-credentials:** the credential protocol refuses NUL, CR and LF in every field (the newline-injection class of CVE-2020-5260), and the contract suite pins this.
- **git-cli-rewrite-engine:** the editor bridges use fixed scripts with quoted paths, and mergetool runs an argument template without a shell.
- **conflict-model:** pure domain code with `render∘parse` identity properties; 95 % mutation score.
- **integration-core:** OAuth uses PKCE S256 and a 24-byte random `state`, compared in constant time; wrong-`state` redirects are answered and ignored up to a limit.
- **adapter-hosting-github** (and gitea, bitbucket-cloud): the token is attached only to URLs under the API origin, cross-origin redirects are refused, and pagination cursors are page numbers, never URLs. GitLab and Bitbucket DC never follow redirects. Rate limits honour `retry-after` and the reset headers.
- **Secrets:** no production log call includes a token. The e2e suites assert that no token or password reaches files, events or logs.
- **`fast-check` devDependencies:** not a defect. `fast-check` is a root devDependency used by 28 packages' tests, so the two packages flagged in review follow the repository's convention.

## 7. Known issues and tech debt

1. **Ports outside `@gitaverse/ports`** (§5, items 1–3). Until these move, the engine record does not describe a full client, the hosting adapters carry copies, and the command-kind casts remain.
2. **No OS × git matrix evidence.** Everything ran on Linux with git 2.43 only. The following are covered only by unit tests with platform seams: Windows askpass (`.cmd` launcher, Win32-OpenSSH fail-closed), ConPTY, `COMSPEC` selection, `sc.exe` and `tasklist` parsing, and the Windows and macOS bundled-git layouts. `matrix.yml` still does not exist.
3. **Credential storage.** The production store is `GitCredentialStore` for both git credentials and hosting tokens. The plan says the host's store should refuse plaintext helper backends; nothing refuses `credential.helper=store` yet, and there is no OS-keychain store.
4. **Benchmarks not gated.** This includes the new 0.3 target (p95 diff latency under 30 auto-fetches, `auto-fetch.bench.ts`). `bench.yml` does not exist.
5. **Blame cache staleness.** The cache key ignores `.mailmap`, `blame.ignoreRevsFile` and similar config, and the watcher is not hooked to `invalidateRepo`. `CachingBlamePort` misreads `:/message` revisions.
6. **Unconfirmed live endpoints.** Azure `https://dev.azure.com/_apis/connectionData` without an organisation, `forkSource`, the identities lookup and the `isFolder` marker are unconfirmed against live Azure. GitLab answers a repeated `POST /approve` with 401, which maps to `AuthFailed`. A retried GitLab `PUT …/merge` after a gateway error can report `notMergeable` for a merge that succeeded.
7. **Rewrite consistency.** M-14's `RevertPort` returns `Err(Conflict)`, while the rewrite ports return `Ok({ status: 'stopped' })`. `OperationStateReader` reports a sequence whose `CHERRY_PICK_HEAD` is gone but whose `.git/sequencer/` remains as `none`. If `takeSide`'s checkout fails, the index is resolved but worktree files are stale (the error is returned).
8. **Integrated terminal environment.** Only an allowlist reaches the shell, so `SSH_AUTH_SOCK`, `GPG_TTY`, proxies and `EDITOR` do not. That is safe, but `git push` over SSH inside the terminal will not see the agent unless the host passes them.
9. **Session disposal.** `RepositorySession` has no public `disposed`; the host must unregister auto-fetch on `repo.closed`, which `features.ts` does.
10. **Smaller items.** These are minor and logged at their source:
    - `RememberedHosts` stops reading past 10,000 entries while `add` keeps appending.
    - `InMemorySessionStore.fill` ignores a password embedded in the URL.
    - `remote set-head` is not an allowed action.
    - Windows editor presets use bare `code` / `codium` names.
    - A bundle that is not a `RUNTIME_PREFIX` build will not find its helpers (`GIT_EXEC_PATH` cannot be injected).
11. **Mutation gaps** (§4): remote, credentials, integrations, hosting adapters and productivity modules have no score.
12. **host-node coverage** is still the lowest, at 94.72 % lines (`features.ts` 95.3 / 85.7). Mostly wiring fallbacks only e2e tests reach.
13. **Carried from Round 1:**
    - the search regex dialect (JS `RegExp` validated, POSIX ERE run);
    - the undo journal stores `applyPatch` parameters and saved file text (up to 16 MiB for `file.write`) in full;
    - dev-dependency vulnerabilities to triage.

**Resolved from Round 1** (in the Round 2 Prepare step):

- the `@parcel/watcher` nested-directory race (`ShallowTree`; the test retry was removed);
- the three test-only git engines, replaced by the shared real engine in `application-testing` (testing.md §8.1);
- the env allowlist (ADR-0002 amendment 2026-10-21: `GNUPGHOME`, `GIT_SSH_COMMAND`, askpass, display, TLS trust and opt-in trace);
- `CODEOWNERS`.

Moving the tests to the real engine exposed two defects that were then fixed: the undo journal cache shared entries between linked worktrees, and undoing a stash rename restored the wrong slot.

## 8. Deferred: M-51 `adapter-gix`

M-51 is a napi-rs addon over gitoxide. It would implement `GraphSourcePort`, optionally `GraphLayoutPort` and `StatusPort`, and plug in through `createCompositeEngine([gix, cli])`. The plan makes it conditional: it ships only if benchmarks show the CLI engine misses the graph and status targets. That evidence does not exist yet, because the graph-open benchmarks have no baseline gate. Building it would also add a native Rust toolchain to every platform build. It stays deferred until `bench.yml` has measured, on all three OSes:

- graph open on 100k and 1M commits;
- status on 100k files;
- event-loop lag.

An ADR decides then. It must pass the same contract suites and properties as the CLI engine.

## 9. Recommendations for the next step: the Electron UI phase

1. **Before UI work starts (one lead step):**
   - Move the Round 2 ports into `@gitaverse/ports` and add `remote` and the rewrite members to `GitEngine` / `createCompositeEngine`.
   - Replace the vendored hosting copies with re-exports.
   - Append the Round 2 command kinds to `commandKinds` / `undoGuarantees` and remove the casts.
   - Add `lfs` (install, pull, prune) to the allowlist.

   The UI then binds to stable contracts.
2. **Memory gate first.** [ADR-0001](../management/decisions/0001-tech-stack.md) keeps the memory gate as the validation step of the UI phase. Before building screens, build a `host-electron` spike:
   - `utilityProcess` running `createCore()`;
   - a renderer talking over `MessagePortTransport` through the `HostMethods` client;
   - a minimal Canvas graph over `graph.rows`.

   Measure total PSS across all processes with a 100k-commit repository open and the graph scrolled, on all three OSes. The proposed gate is ≤ 250 MB; the team confirms the figure first. The core's own budget stays at 1M rows resident ≤ 150 MB. If the gate fails by a wide margin, ADR-0001's Qt 6 fallback is reconsidered before any UI investment.
3. **OS × git matrix before release work.** Add `matrix.yml` (ubuntu, windows and macos × git 2.39 / 2.43 / latest) running `test:int` and the contract suites. Verify askpass, ConPTY and bundled git there, and record the missing golden corpora.
4. **Secure token storage.** In `host-electron`, implement `CredentialStorePort` for hosting tokens over Electron `safeStorage`, refusing the `basic_text` backend as ADR-0001 requires. `host-node` (dev CLI) should refuse plaintext git helpers for tokens. Write the Node loopback listener so browser OAuth works, and configure OAuth client ids.
5. **Benchmarks and mutation in CI:** add `bench.yml` with baselines (graph open, status, auto-fetch p95), and shard `mutation.yml` per package, including the Round 2 modules.
6. **UI-facing API review.** The API is the UI's only contract. Review `HostMethods` / `HostEvents` once for naming, pagination and event granularity before the renderer depends on it, and move the maintenance methods into an API package.
7. **Keep what worked:**
   - one Opus review per module;
   - the shared real-git test stack;
   - mocked HTTP with network connections disabled;
   - the e2e scans for leaked tokens;
   - module directories that never overlap.
