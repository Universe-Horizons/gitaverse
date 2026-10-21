/** Pure mappers from Bitbucket Cloud 2.0 JSON to the hosting port records. */
import { bool, num, obj, objs, seconds, str, type Obj } from './json.js';
import type {
  HostedCiCheck,
  HostedCiState,
  HostedCiStatus,
  HostedIssue,
  HostedIssueState,
  HostedPrSide,
  HostedPrState,
  HostedPullRequest,
  HostedRepo,
  HostedRepoId,
  HostedReviewState,
  HostedUser,
} from './provider-types.js';

/** Splits `workspace/slug`; `undefined` when it has no two non-empty parts. */
export function repoIdOfFullName(
  host: string,
  fullName: string | undefined,
): HostedRepoId | undefined {
  if (fullName === undefined) return undefined;
  const cut = fullName.lastIndexOf('/');
  if (cut <= 0 || cut === fullName.length - 1) return undefined;
  return { host, owner: fullName.slice(0, cut), name: fullName.slice(cut + 1) };
}

/** `https://<host>/<workspace>/<slug>.git`, the credential-free HTTPS clone URL. */
export function httpsCloneUrl(id: HostedRepoId): string {
  return `https://${id.host}/${id.owner}/${id.name}.git`;
}

/** Removes `user:pass@` from an HTTPS URL (Bitbucket embeds the user name in clone links). */
export function stripUserInfo(href: string): string {
  try {
    const u = new URL(href);
    u.username = '';
    u.password = '';
    return u.href;
  } catch {
    return href;
  }
}

/** A user record; `undefined` when it names nobody. */
export function mapUser(o: Obj | undefined): HostedUser | undefined {
  if (o === undefined) return undefined;
  const login =
    str(o, 'nickname') ??
    str(o, 'username') ??
    str(o, 'display_name') ??
    str(o, 'account_id') ??
    str(o, 'uuid');
  if (login === undefined || login === '') return undefined;
  const name = str(o, 'display_name');
  const avatar = str(obj(obj(o, 'links'), 'avatar'), 'href');
  return {
    login,
    ...(name === undefined || name === login ? {} : { name }),
    ...(avatar === undefined ? {} : { avatarUrl: avatar }),
  };
}

const unknownUser: HostedUser = { login: 'unknown' };

/** A repository record; `undefined` when the object is not a repository. */
export function mapRepo(host: string, o: Obj): HostedRepo | undefined {
  const id = repoIdOfFullName(host, str(o, 'full_name'));
  if (id === undefined) return undefined;
  const links = obj(o, 'links');
  const clones = objs(links, 'clone');
  const https = clones.find((c) => str(c, 'name') === 'https');
  const ssh = clones.find((c) => str(c, 'name') === 'ssh');
  const parent = repoIdOfFullName(host, str(obj(o, 'parent'), 'full_name'));
  const httpsHref = str(https, 'href');
  return {
    id,
    description: str(o, 'description') ?? '',
    private: bool(o, 'is_private') ?? true,
    fork: parent !== undefined,
    parent: parent ?? null,
    defaultBranch: str(obj(o, 'mainbranch'), 'name') ?? null,
    webUrl: str(obj(links, 'html'), 'href') ?? `https://${host}/${id.owner}/${id.name}`,
    httpsCloneUrl: httpsHref === undefined ? httpsCloneUrl(id) : stripUserInfo(httpsHref),
    sshCloneUrl: str(ssh, 'href') ?? null,
    updatedAt: seconds(str(o, 'updated_on')),
  };
}

/** `open`, `closed` (declined or superseded) or `merged`. */
export function mapPrState(state: string | undefined): HostedPrState {
  switch (state?.toUpperCase() ?? '') {
    case 'MERGED':
      return 'merged';
    case 'DECLINED':
    case 'SUPERSEDED':
      return 'closed';
    default:
      return 'open';
  }
}

/**
 * Aggregated review state from `participants`: any `changes_requested` wins; with reviewers,
 * all approved is `approved` and otherwise `reviewRequired`; without reviewers any approval
 * counts.
 */
export function reviewStateOf(participants: readonly Obj[]): HostedReviewState {
  const reviewers = participants.filter((p) => str(p, 'role') === 'REVIEWER');
  const approved = (p: Obj): boolean =>
    bool(p, 'approved') === true || str(p, 'state') === 'approved';
  if (participants.some((p) => str(p, 'state') === 'changes_requested')) return 'changesRequested';
  if (reviewers.length > 0) return reviewers.every(approved) ? 'approved' : 'reviewRequired';
  return participants.some(approved) ? 'approved' : 'none';
}

function mapSide(host: string, o: Obj | undefined): HostedPrSide {
  const repo = repoIdOfFullName(host, str(obj(o, 'repository'), 'full_name'));
  return {
    ref: str(obj(o, 'branch'), 'name') ?? '',
    sha: str(obj(o, 'commit'), 'hash') ?? '',
    repo: repo ?? null,
    cloneUrl: repo === undefined ? null : httpsCloneUrl(repo),
  };
}

/** A pull request record; `undefined` when the object has no id. */
export function mapPullRequest(host: string, o: Obj): HostedPullRequest | undefined {
  const number = num(o, 'id');
  if (number === undefined) return undefined;
  const state = mapPrState(str(o, 'state'));
  const reviewers = objs(o, 'reviewers')
    .map((r) => mapUser(r))
    .filter((u): u is HostedUser => u !== undefined);
  const base = mapSide(host, obj(o, 'destination'));
  const baseRepo = base.repo;
  const webUrl =
    str(obj(obj(o, 'links'), 'html'), 'href') ??
    (baseRepo === null
      ? `https://${host}`
      : `https://${host}/${baseRepo.owner}/${baseRepo.name}/pull-requests/${number}`);
  return {
    number,
    title: str(o, 'title') ?? '',
    body: str(o, 'description') ?? '',
    state,
    draft: bool(o, 'draft') ?? false,
    author: mapUser(obj(o, 'author')) ?? unknownUser,
    webUrl,
    head: mapSide(host, obj(o, 'source')),
    base,
    labels: [],
    assignees: [],
    reviewers,
    reviewState: reviewStateOf(objs(o, 'participants')),
    mergeable: null,
    createdAt: seconds(str(o, 'created_on')),
    updatedAt: seconds(str(o, 'updated_on')),
    mergedAt: state === 'merged' ? seconds(str(o, 'updated_on')) : null,
  };
}

const closedIssueStates: ReadonlySet<string> = new Set([
  'resolved',
  'duplicate',
  'invalid',
  'wontfix',
  'closed',
]);

/** `open` for new/open/on hold, `closed` for every resolved state. */
export function mapIssueState(state: string | undefined): HostedIssueState {
  return state !== undefined && closedIssueStates.has(state.toLowerCase()) ? 'closed' : 'open';
}

/** An issue record; `undefined` when the object has no id. */
export function mapIssue(host: string, repo: HostedRepoId, o: Obj): HostedIssue | undefined {
  const number = num(o, 'id');
  if (number === undefined) return undefined;
  const assignee = mapUser(obj(o, 'assignee'));
  return {
    number,
    key: `#${number}`,
    title: str(o, 'title') ?? '',
    body: str(obj(o, 'content'), 'raw') ?? '',
    state: mapIssueState(str(o, 'state')),
    author: mapUser(obj(o, 'reporter')) ?? unknownUser,
    webUrl:
      str(obj(obj(o, 'links'), 'html'), 'href') ??
      `https://${host}/${repo.owner}/${repo.name}/issues/${number}`,
    labels: [],
    assignees: assignee === undefined ? [] : [assignee],
    createdAt: seconds(str(o, 'created_on')),
    updatedAt: seconds(str(o, 'updated_on')),
  };
}

/** Bitbucket commit-status states to {@link HostedCiState}. */
export function mapCiState(state: string | undefined): HostedCiState {
  switch (state?.toUpperCase() ?? '') {
    case 'SUCCESSFUL':
      return 'success';
    case 'FAILED':
      return 'failure';
    case 'INPROGRESS':
      return 'pending';
    case 'STOPPED':
      return 'error';
    default:
      return 'error';
  }
}

/** Combined state: failure beats error beats pending beats success; no checks is `none`. */
export function combineCi(checks: readonly HostedCiCheck[]): HostedCiState {
  if (checks.length === 0) return 'none';
  for (const s of ['failure', 'error', 'pending'] as const) {
    if (checks.some((c) => c.state === s)) return s;
  }
  return 'success';
}

/**
 * Latest status per `key` (Bitbucket lists history), mapped to checks and combined.
 *
 * @param pageUrl the provider's page for the commit.
 */
export function mapCiStatus(
  sha: string,
  statuses: readonly Obj[],
  pageUrl: string,
): HostedCiStatus {
  const latest = new Map<string, Obj>();
  for (const s of statuses) {
    const key = str(s, 'key') ?? str(s, 'name') ?? str(s, 'uuid') ?? '';
    const known = latest.get(key);
    const at = (x: Obj): number => seconds(str(x, 'updated_on') ?? str(x, 'created_on'));
    if (known === undefined || at(s) >= at(known)) latest.set(key, s);
  }
  const checks: HostedCiCheck[] = [...latest.entries()].map(([key, s]) => {
    const description = str(s, 'description');
    return {
      name: str(s, 'name') ?? key,
      state: mapCiState(str(s, 'state')),
      url: str(s, 'url') ?? null,
      ...(description === undefined || description === '' ? {} : { description }),
    };
  });
  return { sha, state: combineCi(checks), checks, url: pageUrl };
}
