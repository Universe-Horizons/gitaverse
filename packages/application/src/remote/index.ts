/**
 * Remote services (module M-27, milestone 0.3): remotes, fetch with undo, auto-fetch, pull
 * strategies, push with upstream creation and lease suggestion, clone, the credential request
 * flow, proxy/CA settings, LFS basics and commit-and-push. Features F-052, F-068, F-071–F-082,
 * F-084.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-27), kept minimal:
 *
 * 1. Ports. `@git-averse/ports` has no `RemotePort`, `CredentialStorePort` or merge/rebase ports
 *    yet, and `application` may not import `git-cli-engine` or `adapter-credentials`. The ports
 *    are declared consumer-side in `ports.ts`, structurally identical to M-25's and M-26's own
 *    (and a subset of M-29's `MergePort.merge`/`RebasePort.start`), and are injected: the
 *    session engine is not used for them because `createCompositeEngine` routes only the
 *    Round 1 port keys and would drop a `remote` member. When the lead moves the types to
 *    ports, `ports.ts` becomes a re-export and nothing else changes.
 * 2. Command kinds. `remote.add`, `remote.remove`, `remote.rename`, `remote.setUrl`, `fetch`,
 *    `pull`, `push`, `push.tags` and `push.delete` are not in the pipeline's closed
 *    `commandKinds` (M-18); like `file.write` (M-45) they register under their own names and
 *    the facades cast the spec once. Parameters and results are the exported
 *    `RemoteCommandParams`/`RemoteCommandResults` maps.
 * 3. `remoteHandlers` is a function of `{ remote, network, merge?, rebase? }` (handlers need the
 *    injected ports), not a constant; `createRemoteServices` builds the shared runtime and
 *    returns the bound `handlers` for registration, plus every facade.
 * 4. Fetch runs outside the write lock. A network transfer under the exclusive repository lock
 *    would block every read (graph, diffs, status) for its duration. `FetchService` runs
 *    `git fetch` with no lock (fetches of one repository are serialised by a `NetworkGate`),
 *    then journals the ref changes with a short `fetch` command (inside the lock) whose custom
 *    undo/redo move them back/forward with compare-and-swap ("ref-restore undo").
 *    `FETCH_HEAD` and downloaded objects are not restored. Auto-fetch is not journaled.
 *    `pull`, `push*` are network-kind handlers with `kill` cancellation inside the lock.
 * 5. Pull. Fast-forwards use `reset --keep` (no merge port needed; local changes are kept,
 *    `WouldOverwrite` when one would be lost); diverged histories need the injected merge or
 *    rebase port (else `Unsupported`, `reason: 'divergedNeedsIntegration'`). `auto` follows
 *    `branch.<b>.rebase` > `pull.rebase` > `pull.ff` (`selectPullStrategy`, exported); an explicit
 *    rebase setting wins over `pull.ff = only`; `interactive` runs as a plain rebase. Pull
 *    undo is `reset --keep` back plus the fetched refs. A failed pull (diverged with
 *    `ff-only`, conflicts in the integration port's error) keeps the fetched refs and is not
 *    journaled.
 * 6. Push. Not undoable (it changes the remote). The upstream prompt flow is an error value:
 *    `PreconditionFailed` with `reason: 'noUpstream'`, `suggestedRemote`, `suggestedBranch`
 *    and `remotes`; the host asks and calls again with `setUpstream: { remote, branch }`
 *    (`PushService.resolve` previews it). Non-fast-forward rejections become `NonFastForward`
 *    with `suggestion: 'forceWithLease'` and `expect` (the remote-tracking value the user saw);
 *    force pushes always use an explicit lease value because auto-fetch keeps moving the
 *    tracking ref. Additive: `pushTags`, `deleteRemoteRefs` (F-078), `followTags`, `noVerify`.
 * 7. `CredentialRequestFlow` emits `credential.requested` (event naming rule) and resolves with
 *    `credential.resolved`; `respond(requestId, answer | null)` returns `Result`. Answers to a
 *    user-name prompt may carry the password (one dialog per host); `remember: 'session'`
 *    keeps answers in memory only (git's helpers store approved credentials themselves).
 *    `forgetAll` clears memory and calls `CredentialStorePort.forgetAll`.
 * 8. `ProxyService` has per-command settings (`configure`, applied to every network command
 *    through `NetworkOptions.proxy`) and git configuration (`read`/`write` of `http.proxy`,
 *    `http.sslCAInfo`); proxy URLs with credentials are refused, TLS verification cannot be
 *    disabled. `LfsService` covers status and tracking patterns in `.gitattributes`; `git lfs`
 *    install/pull/prune need `lfs` in the git-cli-exec allowlist (M-25 limitation).
 * 9. `CompositeCommand` is generic (`steps`, `run`); a first-step failure is `Err`, a later one
 *    `Ok({ status: 'partial', steps })`. Commit-and-push is `RemoteServices.commitAndPush`.
 * 10. `AutoFetchScheduler.configure(session, { intervalMin, immediate? })` returns `Result`;
 *    `pause(reason)`/`resume(reason?)` (no reason: every pause); additive `unregister`,
 *    `status`, `dispose`, `events`. Writes defer a due fetch to the end of the write; backoff
 *    doubles the interval per failure up to `maxBackoffMs`; `NotARepository` stops it.
 * 11. Remote management undo restores the first push URL and fetch refspec only (the config
 *    port cannot add multi-valued keys), never `refs/remotes/<name>/HEAD`, and refuses when a
 *    URL contained credentials (they are never journaled).
 */
export * from './ports.js';
export * from './types.js';
export {
  remoteHandlers,
  registerRemoteHandlers,
  trackingRefOf,
  withLeaseSuggestion,
  type RemoteHandler,
  type RemoteHandlerDeps,
} from './handlers/index.js';
export { NetworkGate, type NetworkRuntime } from './internal/network.js';
export {
  selectPullStrategy,
  parseGitBool,
  type PullConfig,
  type PullStrategy,
  type PullStrategySource,
} from './strategy.js';
export {
  RemoteService,
  FetchService,
  PullService,
  PushService,
  CloneService,
  type FetchCallOptions,
  type FetchOutcome,
  type FetchRequest,
  type NetworkCallOptions,
  type PullRequest,
  type PushRequest,
  type RemoteServiceDeps,
} from './services.js';
export {
  CredentialRequestFlow,
  type CredentialContext,
  type CredentialFlowEvents,
  type CredentialOutcome,
  type CredentialRequestEvent,
  type CredentialRequestFlowDeps,
  type CredentialResponse,
  type CredentialScope,
} from './credential-flow.js';
export {
  ProxyService,
  isValidProxyUrl,
  validateProxySettings,
  type GitProxyChange,
  type GitProxyConfig,
} from './proxy-service.js';
export {
  LfsService,
  addLfsPatterns,
  isValidLfsPattern,
  lfsAttributes,
  removeLfsPatterns,
} from './lfs-service.js';
export {
  CompositeCommand,
  type CompositeResult,
  type CompositeStep,
  type CompositeStepOutcome,
} from './composite.js';
export {
  AutoFetchScheduler,
  type AutoFetchConfig,
  type AutoFetchEvents,
  type AutoFetchSchedulerDeps,
  type AutoFetchStatus,
} from './auto-fetch.js';
export {
  createRemoteServices,
  type RemoteServices,
  type RemoteServicesDeps,
} from './remote-services.js';
