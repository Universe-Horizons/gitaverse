/**
 * @git-averse/api-hosting (module M-40): the method group of the 0.5 functionality: hosting
 * providers and accounts (several per provider, F-111), OAuth sign-in with PKCE loopback and
 * device flow reported as events (F-102, F-103), repositories, forks, repository creation and
 * SSH key upload of an account, and for an open repository its hosted remotes, pull requests
 * (list, create, merge, review, diff, checkout including worktrees and forks, F-104 to F-106,
 * F-114), CI status and decorations (F-119), the issue tracker setting (F-125) and issues with
 * branch-from-issue (F-123).
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-40), kept minimal:
 *
 * 1. `hostingMethods(deps)` takes `{ services, sessions }`: `services` is the host's
 *    `createIntegrationServices(...)` result (any object with the used members; see
 *    `HostingApiServices`) and `sessions` resolves a `repoId` to its session (as for the local
 *    and remote groups).
 * 2. Method names are `hosting.<area>.<verb>` (`hosting.account.connect`, `hosting.pull.list`,
 *    ...). Events keep the services' own names (`oauth.started/completed/failed`,
 *    `account.connected/updated/disconnected`, `circuit.opened/halfOpened/closed`).
 * 3. OAuth. `hosting.oauth.start` answers with the flow's `info` (what to open or show) as soon
 *    as the flow runs; the outcome is the event `oauth.completed { flowId, accountId }` or
 *    `oauth.failed { flowId, code, reason? }`, correlated by `flowId` (`oauth.started` carries the
 *    same `info`). `hosting.oauth.cancel` ends a flow with `Cancelled` (an `oauth.failed` event).
 * 4. Tokens. The wire carries a token only as the parameter of `hosting.account.connect`; the
 *    handler brands it `Secret` before the service sees it. No result or event schema has a
 *    place for one, URLs are redacted, and the tests scan every DTO for the test tokens.
 * 5. Account-scoped methods (`hosting.repo.*`, `hosting.fork.*`, `hosting.sshKey.upload`,
 *    `hosting.account.user`) take an `accountId` and address repositories as `owner` and `name`
 *    on that account's host. Repository-scoped methods (`hosting.pull.*`, `hosting.issue.*`,
 *    `hosting.ci.*`, `hosting.remote.list`, `hosting.decorations.*`) take a `repoId` and use
 *    the hosted remote of that repository (`remote` selects another one).
 * 6. Journaled operations are the PR checkout (`{ opId, journalEntryIds, checkout }`: one entry
 *    per remote add, fetch, branch and upstream step, each undoable) and
 *    `hosting.issue.createBranch` (`{ opId, journalEntryId?, branch, linked, issue }`); both use
 *    the request's correlation id as operation id so `commands.cancel` names it. Everything
 *    else changes the server, not the repository, and is not journaled.
 * 7. `hosting.pull.diff` answers `{ diff, truncated }`: diffs longer than `maxDiffChars` are
 *    cut (never inside a surrogate pair) and flagged. Tracker settings
 *    (`hosting.tracker.*`) are keyed by repository id and do not need the repository open.
 * 8. Additive methods beyond the sketch: `hosting.provider.list`, `hosting.account.user`,
 *    `hosting.oauth.cancel/active`, `hosting.remote.list`, `hosting.pull.forBranch/templates`,
 *    `hosting.ci.status`, `hosting.decorations.*`, `hosting.issue.branchName`.
 */
export {
  hostingMethods,
  hostingMethodNames,
  hostingEventNames,
  bridgeEvents,
  type HostingApiServices,
  type HostingDeps,
} from './methods.js';
export { hostingDto, redactedText } from './dto.js';
export {
  hostingSchemas,
  hasControl,
  maxBodyChars,
  maxDiffChars,
  maxListItems,
  accountSchema,
  type DecorationsDto,
  type HostedCiStatusDto,
  type HostedIssueDto,
  type HostedPullRequestDto,
  type HostedRemoteDto,
  type HostedRepoDto,
  type HostedRepoIdDto,
  type HostedUserDto,
  type HostingAccountDto,
  type HostingCoreEvents,
  type HostingCoreMethods,
  type HostingEventName,
  type HostingEvents,
  type HostingMethodName,
  type HostingMethods,
  type IssueLinkDto,
  type OAuthFlowInfoDto,
  type PullRequestCheckoutDto,
  type TrackerConfigDto,
} from './schemas.js';
