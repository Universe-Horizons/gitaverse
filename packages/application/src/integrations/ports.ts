/**
 * The ports of integration-core (M-33): `HostingProviderPort` and its records, the
 * `ProviderFactory` plug-in shape, `LoopbackListenerPort` (OAuth redirect listener) and
 * `SecureRandomPort`.
 *
 * Declared consumer-side because `@git-averse/ports` has no hosting ports yet and this module may
 * only touch its own directory. The file imports nothing but `@git-averse/kernel` and
 * `@git-averse/ports`, so the lead can move it into `@git-averse/ports` verbatim (the hosting
 * adapters M-34..M-39 may import only kernel, domain and ports); then it becomes a re-export.
 *
 * Error conventions every provider follows (pinned by `hosting-provider.contract.ts`):
 * - `AuthFailed`: 401, or 403 without a rate-limit signal (bad, expired or under-scoped token).
 * - `NotFound`: unknown repository, pull request, issue or user (also 404 for private data).
 * - `InvalidArgument`: input the provider refused (422 validation errors).
 * - `PreconditionFailed`: the provider refused the state change (`reason`: `notMergeable`,
 *   `headChanged`, `alreadyExists`, `draft`, ...).
 * - `Io` with `retryable: true`: network failures and 5xx; rate limits add
 *   `details.reason = 'rateLimited'` and `details.retryAfterMs` (from `Retry-After` or the reset
 *   header).
 * - `Timeout` / `Cancelled`: the call's deadline elapsed / its signal aborted.
 * - `Unsupported`: the provider has no such feature (`details.feature`).
 * Tokens never appear in records, errors or logs.
 */
import type { AsyncResult, CallOptions, Logger, Release, Secret } from '@git-averse/kernel';
import type { ClockPort, HttpClientPort } from '@git-averse/ports';

// ---------------------------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------------------------

/**
 * Identifies a hosted repository. `owner` is everything before the repository name (a user, an
 * organisation, a GitLab group path `group/sub`, an Azure DevOps `org/project`, a Bitbucket DC
 * project key); `host` is the lower-case host name with `:port` when it is not the default.
 */
export interface HostedRepoId {
  readonly host: string;
  readonly owner: string;
  readonly name: string;
}

/** A user on a hosting provider. */
export interface HostedUser {
  readonly login: string;
  readonly name?: string;
  readonly avatarUrl?: string;
}

/** A hosted repository. */
export interface HostedRepo {
  readonly id: HostedRepoId;
  readonly description: string;
  readonly private: boolean;
  readonly fork: boolean;
  /** The repository this one was forked from. */
  readonly parent: HostedRepoId | null;
  readonly defaultBranch: string | null;
  readonly webUrl: string;
  readonly httpsCloneUrl: string;
  readonly sshCloneUrl: string | null;
  /** Unix seconds. */
  readonly updatedAt: number;
}

/** One page of a paginated listing; `nextCursor` is opaque and `null` on the last page. */
export interface HostedPage<T> {
  readonly items: readonly T[];
  readonly nextCursor: string | null;
}

/** Pagination input. `perPage` is clamped by the provider (1..100). */
export interface HostedPageQuery {
  readonly cursor?: string;
  readonly perPage?: number;
}

/** Input of {@link HostingProviderPort.repos}. */
export interface HostedRepoQuery extends HostedPageQuery {
  /** `mine`: owned by the user; `member`: every repository the user can access. */
  readonly affiliation?: 'mine' | 'member';
  /** Restrict to one owner (organisation, group). */
  readonly owner?: string;
  readonly search?: string;
}

/** Input of `HostingProviderPort.createRepo`. */
export interface HostedRepoSpec {
  readonly name: string;
  /** Organisation or group; absent: the user's namespace. */
  readonly owner?: string;
  readonly description?: string;
  readonly private: boolean;
  /** Create an initial commit (README). */
  readonly initialize?: boolean;
}

/** Input of `forks.create`. */
export interface HostedForkSpec {
  /** Target organisation or group; absent: the user's namespace. */
  readonly owner?: string;
  readonly name?: string;
}

/** Combined CI state of a commit. `none`: no CI reported anything. */
export type HostedCiState = 'success' | 'failure' | 'pending' | 'error' | 'none';

/** One CI check or status context. */
export interface HostedCiCheck {
  readonly name: string;
  readonly state: HostedCiState;
  readonly url: string | null;
  readonly description?: string;
}

/** CI status of a commit (F-119). */
export interface HostedCiStatus {
  readonly sha: string;
  readonly state: HostedCiState;
  readonly checks: readonly HostedCiCheck[];
  /** The provider's page for this commit's CI. */
  readonly url: string | null;
}

/** State of a pull request. */
export type HostedPrState = 'open' | 'closed' | 'merged';

/** Aggregated review state. */
export type HostedReviewState = 'approved' | 'changesRequested' | 'reviewRequired' | 'none';

/** One side of a pull request. `repo` / `cloneUrl` are `null` when the fork was deleted. */
export interface HostedPrSide {
  /** Branch name (no `refs/heads/`). */
  readonly ref: string;
  readonly sha: string;
  readonly repo: HostedRepoId | null;
  readonly cloneUrl: string | null;
}

/** A pull (merge) request. */
export interface HostedPullRequest {
  readonly number: number;
  readonly title: string;
  readonly body: string;
  readonly state: HostedPrState;
  readonly draft: boolean;
  readonly author: HostedUser;
  readonly webUrl: string;
  readonly head: HostedPrSide;
  readonly base: HostedPrSide;
  /**
   * A ref on the base repository that holds the head commit (`refs/pull/7/head`,
   * `refs/merge-requests/7/head`); absent when the provider has none (Bitbucket).
   */
  readonly checkoutRef?: string;
  readonly labels: readonly string[];
  readonly assignees: readonly HostedUser[];
  readonly reviewers: readonly HostedUser[];
  readonly reviewState: HostedReviewState;
  /** `null`: unknown or still being computed. */
  readonly mergeable: boolean | null;
  /** Unix seconds. */
  readonly createdAt: number;
  readonly updatedAt: number;
  readonly mergedAt: number | null;
}

/** Input of `pullRequests.list`. */
export interface HostedPrQuery extends HostedPageQuery {
  /** Default `open`; `all` lists every state. */
  readonly state?: HostedPrState | 'all';
  readonly author?: string;
  readonly assignee?: string;
  readonly reviewer?: string;
  /** Head branch name (same repository or `owner:branch` for a fork). */
  readonly head?: string;
  readonly base?: string;
  /** Provider-native search syntax. */
  readonly search?: string;
}

/** Input of `pullRequests.create` (F-104, F-113). */
export interface HostedPrSpec {
  readonly title: string;
  readonly body: string;
  /** Head branch; `repo` names the fork it lives in (absent: the base repository). */
  readonly head: { readonly branch: string; readonly repo?: HostedRepoId };
  readonly base: string;
  readonly draft: boolean;
  readonly reviewers: readonly string[];
  readonly assignees: readonly string[];
  readonly labels: readonly string[];
}

/** Merge methods (F-114). */
export type HostedMergeMethod = 'merge' | 'squash' | 'rebase';

/** Input of `pullRequests.merge`. */
export interface HostedMergeSpec {
  readonly method: HostedMergeMethod;
  /** Refuse (`PreconditionFailed`, `reason: 'headChanged'`) if the head moved. */
  readonly expectedHeadSha?: string;
  readonly title?: string;
  readonly message?: string;
  readonly deleteBranch?: boolean;
}

/** What a merge did. */
export interface HostedMergeResult {
  readonly merged: boolean;
  readonly sha: string | null;
}

/** A line comment of a review (F-116); `suggestion` renders as a suggested change. */
export interface HostedReviewComment {
  readonly path: string;
  readonly line: number;
  readonly side: 'left' | 'right';
  readonly body: string;
  readonly suggestion?: string;
}

/** Input of `pullRequests.review`. */
export interface HostedReviewSpec {
  readonly event: 'approve' | 'requestChanges' | 'comment';
  readonly body: string;
  readonly comments: readonly HostedReviewComment[];
}

/** A submitted review. */
export interface HostedReview {
  readonly id: string;
  readonly state: HostedReviewSpec['event'];
  readonly webUrl: string | null;
}

/** State of an issue. */
export type HostedIssueState = 'open' | 'closed';

/** An issue (F-123). */
export interface HostedIssue {
  readonly number: number;
  /** Display key (`#12`, `PROJ-12`). */
  readonly key: string;
  readonly title: string;
  readonly body: string;
  readonly state: HostedIssueState;
  readonly author: HostedUser;
  readonly webUrl: string;
  readonly labels: readonly string[];
  readonly assignees: readonly HostedUser[];
  readonly createdAt: number;
  readonly updatedAt: number;
}

/** Input of `issues.list`. */
export interface HostedIssueQuery extends HostedPageQuery {
  /** Default `open`. */
  readonly state?: HostedIssueState | 'all';
  readonly assignee?: string;
  readonly author?: string;
  readonly labels?: readonly string[];
  /** Provider-native filter syntax (F-123). */
  readonly search?: string;
}

/** Input of `issues.create`. */
export interface HostedIssueSpec {
  readonly title: string;
  readonly body: string;
  readonly labels: readonly string[];
  readonly assignees: readonly string[];
}

/** Input of `issues.update`; absent fields stay. */
export interface HostedIssuePatch {
  readonly title?: string;
  readonly body?: string;
  readonly state?: HostedIssueState;
  readonly labels?: readonly string[];
  readonly assignees?: readonly string[];
}

/** A pull request template of a repository (F-113). */
export interface HostedPrTemplate {
  /** File name, or `default`. */
  readonly name: string;
  readonly body: string;
}

/** An uploaded SSH key (F-112). */
export interface HostedSshKey {
  readonly id: string;
  readonly title: string;
}

// ---------------------------------------------------------------------------------------------
// The provider port
// ---------------------------------------------------------------------------------------------

/** One authenticated (or anonymous) connection to a hosting provider. */
export interface HostingProviderPort {
  /** The factory id (`github`, `gitlab`, ...). */
  readonly id: string;
  /** Whether this connection serves `host` (lower case, `:port` optional). */
  matches(host: string): boolean;
  /** The authenticated user; Err with `AuthFailed` when anonymous or the token is bad. */
  currentUser(o?: CallOptions): AsyncResult<HostedUser>;
  repos(query: HostedRepoQuery, o?: CallOptions): AsyncResult<HostedPage<HostedRepo>>;
  /** One repository. */
  repo(id: HostedRepoId, o?: CallOptions): AsyncResult<HostedRepo>;
  readonly forks: {
    list(
      repo: HostedRepoId,
      page?: HostedPageQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedRepo>>;
    create(repo: HostedRepoId, spec: HostedForkSpec, o?: CallOptions): AsyncResult<HostedRepo>;
  };
  createRepo(spec: HostedRepoSpec, o?: CallOptions): AsyncResult<HostedRepo>;
  readonly pullRequests: {
    list(
      repo: HostedRepoId,
      query: HostedPrQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedPullRequest>>;
    get(repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedPullRequest>;
    create(repo: HostedRepoId, spec: HostedPrSpec, o?: CallOptions): AsyncResult<HostedPullRequest>;
    merge(
      repo: HostedRepoId,
      number: number,
      spec: HostedMergeSpec,
      o?: CallOptions,
    ): AsyncResult<HostedMergeResult>;
    review(
      repo: HostedRepoId,
      number: number,
      spec: HostedReviewSpec,
      o?: CallOptions,
    ): AsyncResult<HostedReview>;
    /** The full unified diff of the pull request (F-115). */
    diff(repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string>;
  };
  readonly issues: {
    list(
      repo: HostedRepoId,
      query: HostedIssueQuery,
      o?: CallOptions,
    ): AsyncResult<HostedPage<HostedIssue>>;
    get(repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<HostedIssue>;
    create(repo: HostedRepoId, spec: HostedIssueSpec, o?: CallOptions): AsyncResult<HostedIssue>;
    update(
      repo: HostedRepoId,
      number: number,
      patch: HostedIssuePatch,
      o?: CallOptions,
    ): AsyncResult<HostedIssue>;
  };
  /** CI status of a commit (sha) or branch head. */
  ciStatus(repo: HostedRepoId, ref: string, o?: CallOptions): AsyncResult<HostedCiStatus>;
  /** Pull request templates of the repository (empty when there are none). */
  templates(repo: HostedRepoId, o?: CallOptions): AsyncResult<readonly HostedPrTemplate[]>;
  /** Adds an OpenSSH public key (`type base64 [comment]`) to the user's account (F-112). */
  uploadSshKey(title: string, publicKey: string, o?: CallOptions): AsyncResult<HostedSshKey>;
}

// ---------------------------------------------------------------------------------------------
// Factories (plug-in point)
// ---------------------------------------------------------------------------------------------

/** OAuth 2 endpoints of a provider for one host (RFC 6749, 7636 PKCE, 8628 device flow). */
export interface OAuthEndpoints {
  readonly authorizeUrl: string;
  readonly tokenUrl: string;
  /** Device authorization endpoint; absent: no device flow. */
  readonly deviceAuthorizationUrl?: string;
  readonly scopes: readonly string[];
  /** Separator of the `scope` parameter (default a space; some providers use `,`). */
  readonly scopeSeparator?: string;
  /** Whether the authorization-code flow accepts PKCE (default true). */
  readonly pkce?: boolean;
}

/** What a factory gets to build one connection. */
export interface ProviderContext {
  readonly http: HttpClientPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Lower-case host (`github.com`, `ghe.example.com:8443`). */
  readonly host: string;
  /** API or web base URL for self-hosted instances; absent: the provider's default. */
  readonly baseUrl?: string;
  /**
   * The access token for each request: `null` for anonymous access. Called per request so a
   * refreshed token is picked up; Err with `AuthFailed` when the stored token is gone.
   */
  token(o?: CallOptions): AsyncResult<Secret | null>;
}

/** Splits a remote URL path into a repository id (provider-specific layouts). */
export interface RemotePathInput {
  readonly host: string;
  /** Path without leading `/`, trailing `/` and `.git` (`acme/app`, `scm/PRJ/app`). */
  readonly path: string;
  readonly scheme: 'https' | 'http' | 'ssh' | 'git';
}

/** Builds connections for one provider (GitHub, GitLab, ...). Registered in `ProviderRegistry`. */
export interface ProviderFactory {
  /** Stable id (`github`, `gitlab`, `bitbucketCloud`, `bitbucketDc`, `azure`, `gitea`). */
  readonly id: string;
  readonly displayName: string;
  /** SaaS hosts served without configuration (`github.com`); empty for self-hosted only. */
  readonly defaultHosts: readonly string[];
  /** Whether a remote on `host` belongs to this provider without an account (SaaS hosts). */
  matches(host: string): boolean;
  /**
   * The repository a remote path names, for layouts the generic `owner/name` split gets wrong
   * (Azure `org/project/_git/repo`, Bitbucket DC `scm/PRJ/repo`); `undefined`: not a repository.
   */
  parseRemotePath?(input: RemotePathInput): HostedRepoId | undefined;
  /** OAuth endpoints for `host` (and `baseUrl`); absent or `undefined`: token (PAT) only. */
  oauth?(host: string, baseUrl?: string): OAuthEndpoints | undefined;
  create(ctx: ProviderContext): HostingProviderPort;
}

// ---------------------------------------------------------------------------------------------
// OAuth helpers' ports
// ---------------------------------------------------------------------------------------------

/** The page the loopback listener shows in the browser after the redirect. */
export interface LoopbackPage {
  readonly outcome: 'success' | 'failure';
  /** Plain text, HTML-escaped by the adapter. */
  readonly message: string;
}

/** One request that reached the redirect path. */
export interface LoopbackCallback {
  /** Decoded query parameters (first value of each). */
  readonly query: Readonly<Record<string, string>>;
  /** Answers the browser; called at most once (later calls are ignored). */
  respond(page: LoopbackPage): void;
}

/** A listening redirect endpoint on `127.0.0.1`. `release()` closes it (idempotent). */
export interface LoopbackListener extends Release {
  /** `http://127.0.0.1:<port><path>`. */
  readonly redirectUri: string;
  /**
   * The next request to the redirect path (requests to other paths get a 404 from the adapter).
   *
   * @returns Err with `Cancelled`/`Timeout` per `o`, `Io` when the listener closed.
   */
  next(o?: CallOptions): AsyncResult<LoopbackCallback>;
}

/** Opens loopback redirect listeners (RFC 8252 §7.3) for the OAuth authorization-code flow. */
export interface LoopbackListenerPort {
  /**
   * Listens on `127.0.0.1` on an ephemeral port.
   *
   * @param path the redirect path (`/callback`).
   * @returns Err with `Io` when no port could be bound.
   */
  listen(path: string, o?: CallOptions): AsyncResult<LoopbackListener>;
}

/** Cryptographically secure random bytes (`crypto.randomBytes` in the host). */
export interface SecureRandomPort {
  bytes(length: number): Uint8Array;
}
