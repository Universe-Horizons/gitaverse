/**
 * @git-averse/api-remote (module M-28): the method group of the 0.3 functionality: remotes,
 * fetch (with progress and undo), auto-fetch, pull, push (upstream creation, lease suggestion,
 * tags, remote deletion, commit-and-push), clone, the credential request flow, proxy and CA
 * settings, and LFS basics. Features F-071 to F-080, F-084.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-28), kept minimal:
 *
 * 1. `remoteMethods(deps)` takes `{ services, sessions, clock }`: `services` is the host's
 *    `createRemoteServices(...)` result (any object with the used members; see
 *    `RemoteApiServices`), `sessions` resolves a `repoId` to its session (as for the local
 *    group), and `clock` times the progress throttle.
 * 2. The credential event is named `credential.requested` (the naming rule `area.pastTenseVerb`
 *    and M-27's event) and its resolution `credential.resolved`; the answer is the method
 *    `credential.respond { requestId, answer }` where `answer` is `{ username?, password?,
 *    remember? }`, `{ accept }` (host keys) or `null` (decline). The wire carries the password
 *    as text; the handler brands it `Secret` before it reaches the service. Events never carry
 *    secrets.
 * 3. Progress. `fetch.run` and `clone.run` stream throttled `network.progress` events (first,
 *    phase changes and completion at once; others at most once per `limits.progressThrottleMs`
 *    with a trailing edge; messages in order, capped). `pull.run` and `push.run` progress is the
 *    pipeline's `op.progress` of the local group (the services expose no progress callback
 *    for them). The operation id is the request's correlation id.
 * 4. Event scope: events of a repository go to connections watching it (`repos.open`);
 *    `clone.run` progress and credential prompts without a repository go to every connection.
 * 5. Additive methods: `remote.refs` (ls-remote by remote name or, without `repoId`, by URL or
 *    absolute path only), `push.preview` (what `push.run` would do), `push.commitAndPush`
 *    (partial result when the push fails: the commit stays, journaled), `autoFetch.*`,
 *    `credential.pending/remembered/forgetSession/forgetAll`, `proxy.*`, `lfs.*`.
 * 6. Results of commands are `{ opId, value, warnings, journalEntryId? }` like the local group,
 *    with a typed `value` per method instead of free JSON.
 */
export {
  remoteMethods,
  remoteMethodNames,
  remoteEventNames,
  bridgeEvents,
  type RemoteApiServices,
  type RemoteDeps,
} from './methods.js';
export { remoteCommandKindMethods } from './method-names.js';
export { remoteDto, redactedText, redactedJson, toJson } from './dto.js';
export { ProgressThrottle, maxProgressMessages, type ProgressThrottleDeps } from './progress.js';
export {
  remoteSchemas,
  hasControl,
  type CommitAndPushDto,
  type CredentialRequestDto,
  type FetchValueDto,
  type ProxySettingsDto,
  type PullValueDto,
  type PushPlanDto,
  type PushRefUpdateDto,
  type PushRefsValueDto,
  type PushValueDto,
  type RefChangeDto,
  type RemoteCoreEvents,
  type RemoteCoreMethods,
  type RemoteDto,
  type RemoteEventName,
  type RemoteEvents,
  type RemoteMethodName,
  type RemoteMethods,
  type RemoteRefDto,
  type RemoteRemoveResultDto,
  type RemoteSetUrlResultDto,
  type WarningDto,
} from './schemas.js';
