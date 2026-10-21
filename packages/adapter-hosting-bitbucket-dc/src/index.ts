/**
 * M-37 `adapter-hosting-bitbucket-dc`: `HostingProviderPort` for Bitbucket Data Center / Server
 * (REST 1.0, access tokens as `Bearer`), feature F-117.
 *
 * Deviations and as-built notes:
 *
 * 1. Port types. `HostingProviderPort`, `ProviderFactory` and the `Hosted*` records live in
 *    M-33 (`application/integrations/ports.ts`), which adapters may not import. `ports.ts` here is a
 *    verbatim copy; structural typing makes the two interchangeable. When the lead moves the
 *    port into `@git-averse/ports`, replace `ports.ts` with a re-export. The same applies to the
 *    contract suite (`hosting-provider.contract.ts`, a copy with one addition: `issues: 'none'`
 *    in the subject asserts `Unsupported` instead of listing issues).
 * 2. `bitbucketDcProvider` is the `ProviderFactory`; `createBitbucketDcProvider(retry)` is an
 *    additive variant with tunable backoff.
 * 3. Issues: Data Center has no tracker, every `issues.*` call is `Unsupported`
 *    (`details.feature: 'issues'`). `createRepo({ initialize: true })` is `Unsupported`
 *    (`initializeRepository`); `pullRequests.list({ assignee })` is `Unsupported` (`assignee`).
 *    Labels and assignees of `pullRequests.create` are dropped (no such concept).
 * 4. Repository id: `owner` is the project key (`~user` for personal projects), `name` the slug.
 *    `parseRemotePath` understands `[context/]scm/KEY/slug` and ssh `KEY/slug`. `matches` is
 *    false for every host (self-hosted only); a connection matches its configured host by name.
 * 5. `currentUser` uses `/plugins/servlet/applinks/whoami` (Data Center has no `/user`
 *    endpoint) followed by `/users/{name}`; the result is cached for 60 s per token.
 * 6. `pullRequests.list` cannot filter by source branch server-side: `head` narrows the fetched
 *    page, which can therefore hold fewer than `perPage` items; `nextCursor` still advances.
 * 7. Pagination cursors are the server's numeric `nextPageStart`. Repositories do not report an
 *    update time (`updatedAt: 0`); listings leave `defaultBranch` null (only `repo()` queries it).
 * 8. `checkoutRef` is `refs/pull-requests/N/from`, which Data Center keeps in the target repository.
 * 9. `pullRequests.review` posts the body, the line comments, then the participant status. Data
 *    Center has no atomic review: when a step fails, the comments already posted are deleted again
 *    (best effort, newest first, even after cancellation) and the error carries
 *    `details.partial`, `postedComments` and `rolledBackComments`; the status is never changed.
 */
export { bitbucketDcProvider, createBitbucketDcProvider } from './factory.js';
export { BitbucketDcProvider, providerId } from './provider.js';
export { parseDcRemotePath, resolveServerBase, stripUserinfo } from './urls.js';
export { defaultRetry, parseRetryAfter, type RetryOptions } from './client.js';
export * from './ports.js';
