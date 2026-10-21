/**
 * Remote engine (module M-25, wave 8, milestone 0.3): `RemotePort` over the git CLI — remotes
 * CRUD, `ls-remote`, fetch, push, clone, LFS basics — plus `ProgressParser`, `AskpassBridge`,
 * the network watchdog and kill-class cancellation with the stale lock policy
 * (architecture.md §5, §12; implementation-plan.md M-25).
 *
 * Deviations from the plan's interface sketch, kept minimal:
 *
 * 1. `@git-averse/ports` has no `RemotePort` and `GitEngine` has no `remote` member yet (ports
 *    is outside this module). The port and its records are declared here (`types.ts`) and
 *    `createGitCliRemoteEngine` returns `RemoteEngine = { readonly remote: RemotePort }`, the
 *    shape `Required<Pick<GitEngine, 'remote'>>` will have once the lead adds
 *    `remote?: RemotePort` to `GitEngine` (the types move to ports unchanged).
 * 2. `fetch`/`push`/`clone` return `NetworkOperation<R>`: a `ResultStream<ProgressEvent>` plus
 *    `result: Promise<Result<R>>` (the sketch's "& completion"). Unlike a plain ResultStream it
 *    starts at once and buffers progress (bounded, coalescing), so ignoring progress never
 *    blocks git; `completion` keeps the ResultStream meaning (event count or the error).
 * 3. Option names follow the sketch; additions: fetch `pruneTags`/`unshallow`, push
 *    `forceIfIncludes`/`followTags`/`atomic`/`noVerify`, clone `branch`/`bare`/`noCheckout`/
 *    `origin`/`noTags`/`lfsSkipSmudge`, `NetworkOptions` (`askpass`, `stallTimeoutMs`, `proxy`
 *    for F-084), and `lfsStatus` (LFS basics). `since` is Unix seconds. `forceWithLease` also
 *    accepts explicit `{ ref, expect }` leases. `remove`/`rename`/`setUrl` take names.
 * 4. `AskpassBridge.start(handler)` returns an `AskpassSession` (`env`, `release()`, plus
 *    `pending`, which the watchdog consults so a prompt waiting for the user is never killed,
 *    and `closed`). The handler gets an `AskpassRequest` (`username`, `password`, `passphrase`,
 *    `hostKey`, `other`) and answers with a `Secret` or `null`.
 * 5. Push rejections: `push --porcelain` per-ref rows are rendered back into git's human table
 *    and classified by the shared `StderrClassifier` (`StaleInfo`, `NonFastForward`,
 *    `HookRejected`); the error's `details.updates` lists every ref.
 * 6. Pools are closed before a fetch per `deps.poolDisposal` (default `'win32'`): Windows keeps
 *    open pack files locked; elsewhere closing them would only slow auto-fetch down.
 * 7. Stale lock policy after a kill (`Cancelled`/`Timeout`): within the command's scope
 *    (`refs/**`, `packed-refs.lock`, `shallow.lock`, `config.lock`), lock files that did not
 *    exist before the spawn and were written after it are removed once the killed process
 *    group has exited. A concurrent external git process creating a lock in that window is
 *    indistinguishable (lock files carry no owner); the window is the duration of our command.
 *    A failed or killed clone removes its destination instead.
 * 8. The watchdog timer starts when the command is submitted, so scheduler queueing counts
 *    toward `stallTimeoutMs` (the executor exposes no "spawned" signal).
 *
 * Known dependency limitations (reported to the lead):
 *
 * - git-cli-exec refuses every argv value that `redact` would change. `redact` keeps a bare
 *   SSH login (`ssh://git@host:7999/x`, `git+ssh://`, `ssh+git://`; fixed in the Round 2
 *   audit), but treats any other URL userinfo as a credential, so `https://user@host/x` cannot
 *   be added, cloned or listed by URL; it is refused up front with `reason: 'urlUserinfo'`.
 *   Existing remotes with such URLs work by name.
 * - `lfs` is not in the git-cli-exec subcommand allowlist, so LFS fetch/pull/prune/track
 *   cannot run; LFS support here is detection (`lfsStatus`), `filtering` progress and
 *   `lfsSkipSmudge`.
 * - `remote set-head` is not an allowed `remote` action.
 */
export { createGitCliRemoteEngine } from './engine.js';
export type { GitCliRemoteEngineDeps, PoolDisposalPolicy } from './internal/context.js';
export { ProgressParser } from './progress-parser.js';
export {
  AskpassBridge,
  AskpassBridgeSession,
  classifyPrompt,
  type AskpassBridgeDeps,
} from './askpass-bridge.js';
export { progressPhases } from './types.js';
export type {
  AskpassHandler,
  AskpassKind,
  AskpassRequest,
  AskpassSession,
  CloneFilter,
  CloneKind,
  CloneOptions,
  CloneResult,
  FetchOptions,
  FetchResult,
  Lease,
  LfsStatus,
  LsRemoteOptions,
  LsRemoteResult,
  NetworkOperation,
  NetworkOptions,
  ProgressEvent,
  ProgressMessage,
  ProgressPhase,
  ProgressSource,
  ProgressUpdate,
  ProxySettings,
  PushOptions,
  PushRefStatus,
  PushRefUpdate,
  PushRejection,
  PushResult,
  RefChange,
  RefChangeKind,
  Remote,
  RemoteAddOptions,
  RemoteEngine,
  RemotePort,
  RemoteRef,
  RemoteSetUrlOptions,
} from './types.js';
