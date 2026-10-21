/**
 * M-34 `adapter-hosting-github`: `HostingProviderPort` for GitHub.com, GitHub Enterprise Cloud
 * (`*.ghe.com`) and GitHub Enterprise Server (REST v3 plus GraphQL, Link-header pagination, rate
 * limits, retry with backoff, PAT and OAuth tokens).
 *
 * Public API: `githubProvider` (a `ProviderFactory`), `GithubProvider`, `githubScopes`, and the
 * port types (consumer-side copy, see `hosting-port.ts`).
 *
 * Deviations from the spec (minimal, justified):
 * - The port types are copied into `hosting-port.ts` because they live in `application` (M-33),
 *   which adapters may not import. A later move into `@git-averse/ports` makes it a re-export.
 * - `pullRequests.list` leaves `reviewState` as `none` and `mergeable` as `null` (the REST list
 *   does not carry them; `get` fills both through GraphQL). Filters by author, assignee, reviewer,
 *   free text or the `merged` state use the search API and then read each pull request in full.
 * - `pullRequests.create` requests reviewers, labels and assignees in follow-up calls; if those
 *   fail the pull request is still returned and the failure is logged (no rollback: closing a
 *   pull request the user asked for would be worse than a missing label).
 * - `repos` with a free-text `search` and member affiliation filters each fetched page locally.
 * - Cursors are page numbers, never URLs, so a token can never be sent to a foreign origin.
 */
export { githubProvider, githubScopes } from './factory.js';
export { GithubProvider } from './provider.js';
export { resolveEndpoints, type Endpoints } from './config.js';
export type * from './hosting-port.js';
