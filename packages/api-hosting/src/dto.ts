/**
 * DTO mappers (Mapper pattern) of the hosting group: application records to the plain JSON of
 * the wire schemas.
 *
 * Every URL goes through `redact` (credentials in a URL, credential query parameters and
 * registered secrets never reach a client). Free text that belongs to the user's data (titles,
 * bodies, diffs, labels) is passed through unchanged: it is content, not configuration, and
 * `redact` would rewrite legitimate text such as `?key=` in a description. No mapper accepts a
 * `Secret`: accounts, flows and events carry none by construction (`HostingAccount` has no
 * token field), which the unit tests pin by scanning every DTO for the test tokens.
 */
import type {
  BranchFromIssueResult,
  HostedCiStatus,
  HostedIssue,
  HostedPullRequest,
  HostedRemote,
  HostedRepo,
  HostedRepoId,
  HostedUser,
  HostingAccount,
  IssueLink,
  IssueTrackerConfig,
  OAuthFlowInfo,
  PrDecorationSnapshot,
  PullRequestCheckoutResult,
} from '@git-averse/application';
import { redact } from '@git-averse/kernel';

import { maxDiffChars } from './schemas.js';
import type {
  DecorationsDto,
  HostedCiStatusDto,
  HostedIssueDto,
  HostedPullRequestDto,
  HostedRemoteDto,
  HostedRepoDto,
  HostedRepoIdDto,
  HostedUserDto,
  HostingAccountDto,
  IssueLinkDto,
  OAuthFlowInfoDto,
  PullRequestCheckoutDto,
  TrackerConfigDto,
} from './schemas.js';

/** Redacts a string (registered secrets, URL credentials, authorization headers). */
export function redactedText(text: string): string {
  const r = redact(text);
  // `redact` maps a string to a string; anything else would be a kernel defect.
  return typeof r === 'string' ? r : '';
}

const opt = <K extends string, V>(key: K, value: V | undefined): Partial<Record<K, V>> =>
  // An empty object or a one-key object: safe under `exactOptionalPropertyTypes`.
  // The computed key is `K`, so the object has the declared shape.
  (value === undefined ? {} : { [key]: value }) as Partial<Record<K, V>>;

const url = (u: string | null): string | null => (u === null ? null : redactedText(u));

function user(u: HostedUser): HostedUserDto {
  return {
    login: u.login,
    ...opt('name', u.name),
    ...(u.avatarUrl === undefined ? {} : { avatarUrl: redactedText(u.avatarUrl) }),
  };
}

function repoId(r: HostedRepoId): HostedRepoIdDto {
  return { host: r.host, owner: r.owner, name: r.name };
}

function repo(r: HostedRepo): HostedRepoDto {
  return {
    id: repoId(r.id),
    description: r.description,
    private: r.private,
    fork: r.fork,
    parent: r.parent === null ? null : repoId(r.parent),
    defaultBranch: r.defaultBranch,
    webUrl: redactedText(r.webUrl),
    httpsCloneUrl: redactedText(r.httpsCloneUrl),
    sshCloneUrl: url(r.sshCloneUrl),
    updatedAt: r.updatedAt,
  };
}

function pullRequest(p: HostedPullRequest): HostedPullRequestDto {
  const side = (s: HostedPullRequest['head']) => ({
    ref: s.ref,
    sha: s.sha,
    repo: s.repo === null ? null : repoId(s.repo),
    cloneUrl: url(s.cloneUrl),
  });
  return {
    number: p.number,
    title: p.title,
    body: p.body,
    state: p.state,
    draft: p.draft,
    author: user(p.author),
    webUrl: redactedText(p.webUrl),
    head: side(p.head),
    base: side(p.base),
    ...opt('checkoutRef', p.checkoutRef),
    labels: [...p.labels],
    assignees: p.assignees.map(user),
    reviewers: p.reviewers.map(user),
    reviewState: p.reviewState,
    mergeable: p.mergeable,
    createdAt: p.createdAt,
    updatedAt: p.updatedAt,
    mergedAt: p.mergedAt,
  };
}

function issue(i: HostedIssue): HostedIssueDto {
  return {
    number: i.number,
    key: i.key,
    title: i.title,
    body: i.body,
    state: i.state,
    author: user(i.author),
    webUrl: redactedText(i.webUrl),
    labels: [...i.labels],
    assignees: i.assignees.map(user),
    createdAt: i.createdAt,
    updatedAt: i.updatedAt,
  };
}

function ciStatus(s: HostedCiStatus): HostedCiStatusDto {
  return {
    sha: s.sha,
    state: s.state,
    checks: s.checks.map((c) => ({
      name: c.name,
      state: c.state,
      url: url(c.url),
      ...opt('description', c.description),
    })),
    url: url(s.url),
  };
}

function account(a: HostingAccount): HostingAccountDto {
  return {
    id: a.id,
    providerId: a.providerId,
    host: a.host,
    ...(a.baseUrl === undefined ? {} : { baseUrl: redactedText(a.baseUrl) }),
    login: a.login,
    ...opt('displayName', a.displayName),
    ...(a.avatarUrl === undefined ? {} : { avatarUrl: redactedText(a.avatarUrl) }),
    auth: a.auth,
    scopes: [...a.scopes],
    owners: [...a.owners],
    isDefault: a.isDefault,
    addedAt: a.addedAt,
  };
}

function flowInfo(i: OAuthFlowInfo): OAuthFlowInfoDto {
  if (i.kind === 'pkce') {
    return {
      kind: 'pkce',
      flowId: i.flowId,
      providerId: i.providerId,
      host: i.host,
      authorizeUrl: redactedText(i.authorizeUrl),
      expiresAt: i.expiresAt,
    };
  }
  return {
    kind: 'device',
    flowId: i.flowId,
    providerId: i.providerId,
    host: i.host,
    userCode: i.userCode,
    verificationUri: redactedText(i.verificationUri),
    ...(i.verificationUriComplete === undefined
      ? {}
      : { verificationUriComplete: redactedText(i.verificationUriComplete) }),
    expiresAt: i.expiresAt,
  };
}

function hostedRemote(r: HostedRemote): HostedRemoteDto {
  return {
    remote: r.remote,
    url: redactedText(r.url),
    providerId: r.providerId,
    repo: repoId(r.repo),
    accountId: r.account === null ? null : r.account.id,
  };
}

function provider(f: {
  readonly id: string;
  readonly displayName: string;
  readonly defaultHosts: readonly string[];
  readonly oauth: boolean;
}) {
  return {
    id: f.id,
    displayName: f.displayName,
    defaultHosts: [...f.defaultHosts],
    oauth: f.oauth,
  };
}

function trackerConfig(c: IssueTrackerConfig): TrackerConfigDto {
  switch (c.kind) {
    case 'remote':
      return { kind: 'remote', ...opt('remote', c.remote) };
    case 'repository':
      return {
        kind: 'repository',
        providerId: c.providerId,
        host: c.host,
        owner: c.owner,
        name: c.name,
      };
    case 'none':
      return { kind: 'none' };
  }
}

function issueLink(l: IssueLink): IssueLinkDto {
  return {
    providerId: l.providerId,
    host: l.host,
    owner: l.owner,
    name: l.name,
    number: l.number,
    key: l.key,
    title: l.title,
    webUrl: redactedText(l.webUrl),
  };
}

/** A record keyed by names that come from the provider (branch names, shas): own properties only. */
function record<V, W>(r: Readonly<Record<string, V>>, map: (v: V) => W): Record<string, W> {
  // `fromEntries` defines own data properties, so a key such as `__proto__` stays a plain key.
  return Object.fromEntries(Object.entries(r).map(([k, v]) => [k, map(v)]));
}

function decorations(s: PrDecorationSnapshot): DecorationsDto {
  return {
    providerId: s.providerId,
    partial: s.partial,
    entries: s.entries.map((e) => ({
      remote: e.remote,
      branch: e.branch,
      pullRequest: pullRequest(e.pullRequest),
    })),
    ci: record(s.ci, ciStatus),
    issueLinks: record(s.issueLinks, issueLink),
  };
}

function checkout(r: PullRequestCheckoutResult): PullRequestCheckoutDto {
  return {
    pullRequest: pullRequest(r.pullRequest),
    branch: r.branch,
    remote: r.remote,
    addedRemote: r.addedRemote,
    reusedBranch: r.reusedBranch,
    tracking: r.tracking,
    startPoint: r.startPoint,
    ...(r.worktreePath === undefined ? {} : { worktreePath: r.worktreePath }),
    journalEntryIds: [...r.journalEntryIds],
  };
}

/** The identifiers a created branch reports (its command result). */
function branchCreated(r: BranchFromIssueResult): {
  readonly opId: string;
  readonly journalEntryId?: string;
} {
  return {
    opId: r.created.opId,
    ...(r.created.journalEntryId === undefined ? {} : { journalEntryId: r.created.journalEntryId }),
  };
}

/** Cuts a diff at `max` characters (not inside a surrogate pair) and says so. */
function diff(
  text: string,
  max: number = maxDiffChars,
): { readonly diff: string; readonly truncated: boolean } {
  if (text.length <= max) return { diff: text, truncated: false };
  let end = max;
  const last = text.charCodeAt(end - 1);
  if (last >= 0xd800 && last <= 0xdbff) end--;
  return { diff: text.slice(0, end), truncated: true };
}

/** The mappers of the group. */
export const hostingDto = {
  user,
  repoId,
  repo,
  pullRequest,
  issue,
  ciStatus,
  account,
  flowInfo,
  hostedRemote,
  provider,
  trackerConfig,
  issueLink,
  decorations,
  checkout,
  branchCreated,
  diff,
} as const;
