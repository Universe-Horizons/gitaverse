/**
 * Pure mappers from GitHub REST payloads to the hosting port's records. Payloads are untrusted
 * JSON: every access is checked, missing essentials give `ParseError`, optional fields default.
 */
import { err, ok, type Result } from '@git-averse/kernel';

import { badPayload } from './errors.js';
import type {
  HostedCiCheck,
  HostedCiState,
  HostedCiStatus,
  HostedIssue,
  HostedPrSide,
  HostedPrState,
  HostedPullRequest,
  HostedRepo,
  HostedRepoId,
  HostedReviewState,
  HostedUser,
} from './hosting-port.js';

type Json = Record<string, unknown>;

/** Narrows to a JSON object. */
export function rec(x: unknown): Json | undefined {
  return typeof x === 'object' && x !== null && !Array.isArray(x) // A non-null, non-array object is a JSON object.
    ? (x as Json)
    : undefined;
}

const str = (x: unknown): string | undefined => (typeof x === 'string' ? x : undefined);
const bool = (x: unknown): boolean | undefined => (typeof x === 'boolean' ? x : undefined);
const arr = (x: unknown): readonly unknown[] =>
  // Array.isArray narrowed to any[].
  Array.isArray(x) ? (x as unknown[]) : [];

/** ISO 8601 to Unix seconds; 0 when absent or invalid. */
export function seconds(x: unknown): number {
  if (typeof x !== 'string') return 0;
  const t = Date.parse(x);
  return Number.isNaN(t) ? 0 : Math.floor(t / 1000);
}

function missing(what: string, field: string): Result<never> {
  return err(badPayload(what, `missing or invalid "${field}"`));
}

export function mapUser(x: unknown): Result<HostedUser> {
  const o = rec(x);
  const login = str(o?.['login']);
  if (o === undefined || login === undefined || login === '')
    return missing('reading a user', 'login');
  const name = str(o['name']);
  const avatar = str(o['avatar_url']);
  return ok({
    login,
    ...(name === undefined || name === '' ? {} : { name }),
    ...(avatar === undefined || avatar === '' ? {} : { avatarUrl: avatar }),
  });
}

/** A user that may be `null` (deleted accounts show as `ghost`). */
export function mapUserOrGhost(x: unknown): HostedUser {
  const u = mapUser(x);
  return u.ok ? u.value : { login: 'ghost' };
}

function mapUsers(x: unknown): HostedUser[] {
  const out: HostedUser[] = [];
  for (const u of arr(x)) {
    const m = mapUser(u);
    if (m.ok) out.push(m.value);
  }
  return out;
}

/** The id of a repository payload (`owner.login` + `name`, falling back to `full_name`). */
export function mapRepoId(x: unknown, host: string): Result<HostedRepoId> {
  const o = rec(x);
  if (o === undefined) return missing('reading a repository', 'repository');
  let owner = str(rec(o['owner'])?.['login']);
  let name = str(o['name']);
  const full = str(o['full_name']);
  if ((owner === undefined || name === undefined) && full !== undefined) {
    const i = full.indexOf('/');
    if (i > 0) {
      owner ??= full.slice(0, i);
      name ??= full.slice(i + 1);
    }
  }
  if (owner === undefined || owner === '') return missing('reading a repository', 'owner.login');
  if (name === undefined || name === '') return missing('reading a repository', 'name');
  return ok({ host, owner, name });
}

export function mapRepo(x: unknown, host: string): Result<HostedRepo> {
  const o = rec(x);
  if (o === undefined) return missing('reading a repository', 'repository');
  const id = mapRepoId(o, host);
  if (!id.ok) return id;
  const web = str(o['html_url']);
  const https = str(o['clone_url']);
  if (web === undefined) return missing('reading a repository', 'html_url');
  if (https === undefined) return missing('reading a repository', 'clone_url');
  const parentRaw = rec(o['parent']);
  const parent = parentRaw === undefined ? undefined : mapRepoId(parentRaw, host);
  const ssh = str(o['ssh_url']);
  const branch = str(o['default_branch']);
  return ok({
    id: id.value,
    description: str(o['description']) ?? '',
    private: bool(o['private']) ?? false,
    fork: bool(o['fork']) ?? false,
    parent: parent?.ok === true ? parent.value : null,
    defaultBranch: branch === undefined || branch === '' ? null : branch,
    webUrl: web,
    httpsCloneUrl: https,
    sshCloneUrl: ssh === undefined || ssh === '' ? null : ssh,
    updatedAt: seconds(o['pushed_at'] ?? o['updated_at']) || seconds(o['updated_at']),
  });
}

function mapSide(x: unknown, host: string): Result<HostedPrSide> {
  const o = rec(x);
  const ref = str(o?.['ref']);
  const sha = str(o?.['sha']);
  if (o === undefined || ref === undefined) return missing('reading a pull request', 'ref');
  if (sha === undefined) return missing('reading a pull request', 'sha');
  const repo = rec(o['repo']);
  const id = repo === undefined ? undefined : mapRepoId(repo, host);
  const clone = str(repo?.['clone_url']);
  return ok({
    ref,
    sha,
    repo: id?.ok === true ? id.value : null,
    cloneUrl: clone === undefined || clone === '' ? null : clone,
  });
}

export function prState(o: Json): HostedPrState {
  if (str(o['merged_at']) !== undefined || bool(o['merged']) === true) return 'merged';
  return str(o['state']) === 'closed' ? 'closed' : 'open';
}

export function mapPr(
  x: unknown,
  host: string,
  reviewState: HostedReviewState = 'none',
): Result<HostedPullRequest> {
  const o = rec(x);
  const number = o?.['number'];
  if (o === undefined || typeof number !== 'number' || !Number.isSafeInteger(number))
    return missing('reading a pull request', 'number');
  const head = mapSide(o['head'], host);
  if (!head.ok) return head;
  const base = mapSide(o['base'], host);
  if (!base.ok) return base;
  const web = str(o['html_url']);
  if (web === undefined) return missing('reading a pull request', 'html_url');
  const mergeable = bool(o['mergeable']);
  const mergedAt = str(o['merged_at']);
  return ok({
    number,
    title: str(o['title']) ?? '',
    body: str(o['body']) ?? '',
    state: prState(o),
    draft: bool(o['draft']) ?? false,
    author: mapUserOrGhost(o['user']),
    webUrl: web,
    head: head.value,
    base: base.value,
    checkoutRef: `refs/pull/${number}/head`,
    labels: labelNames(o['labels']),
    assignees: mapUsers(o['assignees']),
    reviewers: mapUsers(o['requested_reviewers']),
    reviewState,
    mergeable: mergeable ?? null,
    createdAt: seconds(o['created_at']),
    updatedAt: seconds(o['updated_at']),
    mergedAt: mergedAt === undefined ? null : seconds(mergedAt),
  });
}

function labelNames(x: unknown): string[] {
  const out: string[] = [];
  for (const l of arr(x)) {
    const name = typeof l === 'string' ? l : str(rec(l)?.['name']);
    if (name !== undefined && name !== '') out.push(name);
  }
  return out;
}

export function mapIssue(x: unknown): Result<HostedIssue> {
  const o = rec(x);
  const number = o?.['number'];
  if (o === undefined || typeof number !== 'number' || !Number.isSafeInteger(number))
    return missing('reading an issue', 'number');
  const web = str(o['html_url']);
  if (web === undefined) return missing('reading an issue', 'html_url');
  return ok({
    number,
    key: `#${number}`,
    title: str(o['title']) ?? '',
    body: str(o['body']) ?? '',
    state: str(o['state']) === 'closed' ? 'closed' : 'open',
    author: mapUserOrGhost(o['user']),
    webUrl: web,
    labels: labelNames(o['labels']),
    assignees: mapUsers(o['assignees']),
    createdAt: seconds(o['created_at']),
    updatedAt: seconds(o['updated_at']),
  });
}

/** Whether an `issues` payload entry is really a pull request. */
export const isPullRequestEntry = (x: unknown): boolean => rec(x)?.['pull_request'] !== undefined;

/** GraphQL `reviewDecision` to the port's review state. */
export function reviewStateOf(decision: unknown): HostedReviewState {
  switch (decision) {
    case 'APPROVED':
      return 'approved';
    case 'CHANGES_REQUESTED':
      return 'changesRequested';
    case 'REVIEW_REQUIRED':
      return 'reviewRequired';
    default:
      return 'none';
  }
}

function statusState(s: unknown): HostedCiState {
  switch (s) {
    case 'success':
      return 'success';
    case 'failure':
      return 'failure';
    case 'error':
      return 'error';
    case 'pending':
      return 'pending';
    default:
      return 'error';
  }
}

function conclusionState(status: unknown, conclusion: unknown): HostedCiState {
  if (status !== 'completed') return 'pending';
  switch (conclusion) {
    case 'success':
    case 'neutral':
    case 'skipped':
      return 'success';
    case 'failure':
    case 'timed_out':
    case 'action_required':
    case 'startup_failure':
      return 'failure';
    default:
      return 'error'; // cancelled, stale, unknown
  }
}

/** Worst state wins: failure, error, pending, success; no checks is `none`. */
export function combineCi(states: readonly HostedCiState[]): HostedCiState {
  if (states.length === 0) return 'none';
  for (const s of ['failure', 'error', 'pending'] as const) if (states.includes(s)) return s;
  return 'success';
}

/** Check contexts of a combined-status payload. */
export function mapStatuses(x: unknown): HostedCiCheck[] {
  const out: HostedCiCheck[] = [];
  for (const s of arr(rec(x)?.['statuses'])) {
    const o = rec(s);
    const name = str(o?.['context']);
    if (o === undefined || name === undefined) continue;
    const description = str(o['description']);
    out.push({
      name,
      state: statusState(o['state']),
      url: str(o['target_url']) ?? null,
      ...(description === undefined ? {} : { description }),
    });
  }
  return out;
}

/** Checks of a check-runs payload. */
export function mapCheckRuns(x: unknown): HostedCiCheck[] {
  const out: HostedCiCheck[] = [];
  for (const c of arr(rec(x)?.['check_runs'])) {
    const o = rec(c);
    const name = str(o?.['name']);
    if (o === undefined || name === undefined) continue;
    const title = str(rec(o['output'])?.['title']);
    out.push({
      name,
      state: conclusionState(o['status'], o['conclusion']),
      url: str(o['html_url']) ?? null,
      ...(title === undefined || title === '' ? {} : { description: title }),
    });
  }
  return out;
}

export function buildCiStatus(
  sha: string,
  checks: readonly HostedCiCheck[],
  url: string | null,
): HostedCiStatus {
  return { sha, state: combineCi(checks.map((c) => c.state)), checks, url };
}
