/**
 * Pure mappers from Gitea REST JSON to the hosting port's records. Every mapper is total over
 * `unknown` input: a payload that lacks required fields is a `ParseError`, optional fields fall
 * back to neutral values (Gitea versions and Forgejo differ in what they send).
 */
import { err, ok, type Result } from '@git-averse/kernel';

import { badPayload, isRecord } from './errors.js';
import type {
  HostedCiCheck,
  HostedCiState,
  HostedCiStatus,
  HostedIssue,
  HostedPrSide,
  HostedPrState,
  HostedPrTemplate,
  HostedPullRequest,
  HostedRepo,
  HostedRepoId,
  HostedReview,
  HostedReviewState,
  HostedSshKey,
  HostedUser,
} from './hosting-port.js';

/** Where a payload came from: the connection's host and web root (for fallback URLs). */
export interface MapContext {
  readonly host: string;
  readonly web: string;
  readonly what: string;
}

type Rec = Record<string, unknown>;

function str(o: Rec, key: string): string | undefined {
  const v = o[key];
  return typeof v === 'string' ? v : undefined;
}

function num(o: Rec, key: string): number | undefined {
  const v = o[key];
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

function rec(o: Rec, key: string): Rec | undefined {
  const v = o[key];
  return isRecord(v) ? v : undefined;
}

function list(o: Rec, key: string): readonly unknown[] {
  const v = o[key];
  return Array.isArray(v) ? v : [];
}

/** ISO 8601 to Unix seconds; invalid, missing or pre-1970 input (Go's zero time) is 0. */
export function toSeconds(iso: string | undefined): number {
  if (iso === undefined) return 0;
  const ms = Date.parse(iso);
  return Number.isNaN(ms) || ms < 0 ? 0 : Math.floor(ms / 1000);
}

/** Like {@link toSeconds}, but `null` for missing values and Go's zero time (`0001-01-01`). */
export function toSecondsOrNull(iso: unknown): number | null {
  if (typeof iso !== 'string') return null;
  const ms = Date.parse(iso);
  return Number.isNaN(ms) || ms <= 0 ? null : Math.floor(ms / 1000);
}

/** A user record; `undefined` when `raw` is not a user. */
export function mapUser(raw: unknown): HostedUser | undefined {
  if (!isRecord(raw)) return undefined;
  const login = str(raw, 'login') ?? str(raw, 'username');
  if (login === undefined || login === '') return undefined;
  const name = str(raw, 'full_name');
  const avatar = str(raw, 'avatar_url');
  return {
    login,
    ...(name === undefined || name === '' ? {} : { name }),
    ...(avatar === undefined || avatar === '' ? {} : { avatarUrl: avatar }),
  };
}

/** The user of `GET /user`. */
export function mapCurrentUser(raw: unknown, ctx: MapContext): Result<HostedUser> {
  const u = mapUser(raw);
  return u === undefined ? err(badPayload(ctx.what, 'missing login')) : ok(u);
}

function users(o: Rec, key: string): HostedUser[] {
  const out: HostedUser[] = [];
  for (const u of list(o, key)) {
    const m = mapUser(u);
    if (m !== undefined) out.push(m);
  }
  return out;
}

/** The repository id of a repository payload. */
export function repoIdOf(raw: Rec, ctx: MapContext): HostedRepoId | undefined {
  const owner = rec(raw, 'owner');
  const name = str(raw, 'name');
  let ownerLogin =
    owner === undefined ? undefined : (str(owner, 'login') ?? str(owner, 'username'));
  if (ownerLogin === undefined) {
    const full = str(raw, 'full_name');
    const slash = full?.indexOf('/') ?? -1;
    if (full !== undefined && slash > 0) ownerLogin = full.slice(0, slash);
  }
  if (ownerLogin === undefined || ownerLogin === '' || name === undefined || name === '')
    return undefined;
  return { host: ctx.host, owner: ownerLogin, name };
}

/** A repository record. */
export function mapRepo(raw: unknown, ctx: MapContext): Result<HostedRepo> {
  if (!isRecord(raw)) return err(badPayload(ctx.what, 'repository is not an object'));
  const id = repoIdOf(raw, ctx);
  if (id === undefined) return err(badPayload(ctx.what, 'repository without owner or name'));
  const parentRaw = rec(raw, 'parent');
  const parent = parentRaw === undefined ? null : (repoIdOf(parentRaw, ctx) ?? null);
  const slug = `${id.owner}/${id.name}`;
  const defaultBranch = str(raw, 'default_branch');
  const ssh = str(raw, 'ssh_url');
  const web = str(raw, 'html_url');
  const https = str(raw, 'clone_url');
  return ok({
    id,
    description: str(raw, 'description') ?? '',
    private: raw['private'] === true,
    fork: raw['fork'] === true,
    parent,
    defaultBranch: defaultBranch === undefined || defaultBranch === '' ? null : defaultBranch,
    webUrl: web === undefined || web === '' ? `${ctx.web}/${slug}` : web,
    httpsCloneUrl: https === undefined || https === '' ? `${ctx.web}/${slug}.git` : https,
    sshCloneUrl: ssh === undefined || ssh === '' ? null : ssh,
    updatedAt: toSeconds(str(raw, 'updated_at')),
  });
}

const wipPrefix = /^\s*(?:\[WIP\]|WIP:)\s*/i;

/** Whether a title carries Gitea's default work-in-progress prefix. */
export function hasWipPrefix(title: string): boolean {
  return wipPrefix.test(title);
}

/** `title` without the work-in-progress prefix. */
export function stripWip(title: string): string {
  return title.replace(wipPrefix, '');
}

/** `title` with the work-in-progress prefix (added once). */
export function addWip(title: string): string {
  return hasWipPrefix(title) ? title : `WIP: ${title}`;
}

function mapSide(raw: unknown, ctx: MapContext): HostedPrSide {
  const o = isRecord(raw) ? raw : {};
  const repoRaw = rec(o, 'repo');
  const repo = repoRaw === undefined ? null : (repoIdOf(repoRaw, ctx) ?? null);
  let cloneUrl: string | null = null;
  if (repo !== null && repoRaw !== undefined) {
    const c = str(repoRaw, 'clone_url');
    cloneUrl = c === undefined || c === '' ? `${ctx.web}/${repo.owner}/${repo.name}.git` : c;
  }
  return { ref: str(o, 'ref') ?? '', sha: str(o, 'sha') ?? '', repo, cloneUrl };
}

/**
 * A pull request record. `reviewState` defaults to what the payload shows (requested reviewers
 * make it `reviewRequired`); `PullRequests.get` refines it from the review list.
 */
export function mapPull(
  raw: unknown,
  ctx: MapContext,
  reviewState?: HostedReviewState,
): Result<HostedPullRequest> {
  if (!isRecord(raw)) return err(badPayload(ctx.what, 'pull request is not an object'));
  const number = num(raw, 'number');
  if (number === undefined || !Number.isSafeInteger(number) || number <= 0)
    return err(badPayload(ctx.what, 'pull request without a number'));
  const author = mapUser(raw['user']);
  if (author === undefined) return err(badPayload(ctx.what, 'pull request without an author'));
  const rawTitle = str(raw, 'title') ?? '';
  const merged = raw['merged'] === true;
  const state: HostedPrState = raw['state'] === 'open' ? 'open' : merged ? 'merged' : 'closed';
  const draft = raw['draft'] === true || hasWipPrefix(rawTitle);
  const reviewers = users(raw, 'requested_reviewers');
  const assignees = users(raw, 'assignees');
  if (assignees.length === 0) {
    const single = mapUser(raw['assignee']);
    if (single !== undefined) assignees.push(single);
  }
  const labels = list(raw, 'labels').flatMap((l) => {
    const n = isRecord(l) ? str(l, 'name') : undefined;
    return n === undefined ? [] : [n];
  });
  const mergeable =
    state === 'open' && typeof raw['mergeable'] === 'boolean' ? raw['mergeable'] : null;
  const web = str(raw, 'html_url');
  const baseRepo = mapSide(raw['base'], ctx).repo;
  const fallbackWeb =
    baseRepo === null ? ctx.web : `${ctx.web}/${baseRepo.owner}/${baseRepo.name}/pulls/${number}`;
  return ok({
    number,
    title: stripWip(rawTitle),
    body: str(raw, 'body') ?? '',
    state,
    draft,
    author,
    webUrl: web === undefined || web === '' ? fallbackWeb : web,
    head: mapSide(raw['head'], ctx),
    base: mapSide(raw['base'], ctx),
    checkoutRef: `refs/pull/${number}/head`,
    labels,
    assignees,
    reviewers,
    reviewState: reviewState ?? (reviewers.length > 0 ? 'reviewRequired' : 'none'),
    mergeable,
    createdAt: toSeconds(str(raw, 'created_at')),
    updatedAt: toSeconds(str(raw, 'updated_at')),
    mergedAt: merged ? toSecondsOrNull(raw['merged_at']) : null,
  });
}

/**
 * The aggregated review state: the newest decisive review (approved or changes requested,
 * neither dismissed) of every reviewer counts; any change request wins, then approvals, then a
 * pending review request.
 */
export function aggregateReviews(
  reviews: readonly unknown[],
  requestedReviewers: number,
): HostedReviewState {
  const latest = new Map<string, { id: number; state: string }>();
  for (const r of reviews) {
    if (!isRecord(r)) continue;
    const state = str(r, 'state');
    if (state !== 'APPROVED' && state !== 'REQUEST_CHANGES') continue;
    if (r['dismissed'] === true) continue;
    const login = mapUser(r['user'])?.login.toLowerCase();
    if (login === undefined) continue;
    const id = num(r, 'id') ?? 0;
    const prev = latest.get(login);
    if (prev === undefined || id >= prev.id) latest.set(login, { id, state });
  }
  const states = [...latest.values()].map((v) => v.state);
  if (states.includes('REQUEST_CHANGES')) return 'changesRequested';
  if (states.includes('APPROVED')) return 'approved';
  return requestedReviewers > 0 ? 'reviewRequired' : 'none';
}

/** An issue record; `undefined` for a pull request (Gitea lists both under `/issues`). */
export function mapIssue(raw: unknown, ctx: MapContext): Result<HostedIssue | undefined> {
  if (!isRecord(raw)) return err(badPayload(ctx.what, 'issue is not an object'));
  if (raw['pull_request'] !== undefined && raw['pull_request'] !== null) return ok(undefined);
  const number = num(raw, 'number');
  if (number === undefined || !Number.isSafeInteger(number) || number <= 0)
    return err(badPayload(ctx.what, 'issue without a number'));
  const author = mapUser(raw['user']);
  if (author === undefined) return err(badPayload(ctx.what, 'issue without an author'));
  const repoRaw = rec(raw, 'repository');
  const slug = repoRaw === undefined ? undefined : str(repoRaw, 'full_name');
  const web = str(raw, 'html_url');
  return ok({
    number,
    key: `#${number}`,
    title: str(raw, 'title') ?? '',
    body: str(raw, 'body') ?? '',
    state: raw['state'] === 'closed' ? 'closed' : 'open',
    author,
    webUrl:
      web === undefined || web === ''
        ? `${ctx.web}/${slug ?? ''}/issues/${number}`.replace('//issues', '/issues')
        : web,
    labels: list(raw, 'labels').flatMap((l) => {
      const n = isRecord(l) ? str(l, 'name') : undefined;
      return n === undefined ? [] : [n];
    }),
    assignees: users(raw, 'assignees'),
    createdAt: toSeconds(str(raw, 'created_at')),
    updatedAt: toSeconds(str(raw, 'updated_at')),
  });
}

/** Maps a commit status state; `warning` is not green, so it counts as `pending`. */
export function mapCiState(raw: unknown): HostedCiState {
  switch (typeof raw === 'string' ? raw.toLowerCase() : '') {
    case 'success':
      return 'success';
    case 'failure':
      return 'failure';
    case 'error':
      return 'error';
    case 'pending':
    case 'warning':
      return 'pending';
    default:
      return 'none';
  }
}

/** The combined status of `GET /repos/{o}/{n}/commits/{ref}/status`. */
export function mapCiStatus(
  raw: unknown,
  ctx: MapContext,
  repoWebUrl: string,
): Result<HostedCiStatus> {
  if (!isRecord(raw)) return err(badPayload(ctx.what, 'status is not an object'));
  const checks: HostedCiCheck[] = [];
  for (const s of list(raw, 'statuses')) {
    if (!isRecord(s)) continue;
    const name = str(s, 'context') ?? '';
    const url = str(s, 'target_url');
    const description = str(s, 'description');
    checks.push({
      name: name === '' ? 'default' : name,
      state: mapCiState(s['status'] ?? s['state']),
      url: url === undefined || url === '' ? null : url,
      ...(description === undefined || description === '' ? {} : { description }),
    });
  }
  const sha = str(raw, 'sha') ?? '';
  const combined = mapCiState(raw['state']);
  const state: HostedCiState =
    checks.length === 0 ? 'none' : combined !== 'none' ? combined : worstState(checks);
  return ok({
    sha,
    state,
    checks,
    url: /^[0-9a-f]{7,64}$/i.test(sha) ? `${repoWebUrl}/commit/${sha}` : null,
  });
}

const severity: readonly HostedCiState[] = ['error', 'failure', 'pending', 'success', 'none'];

/** The most severe state of `checks` (error, failure, pending, success). */
export function worstState(checks: readonly HostedCiCheck[]): HostedCiState {
  for (const s of severity) if (checks.some((c) => c.state === s)) return s;
  return 'none';
}

/** A submitted review. */
export function mapReview(
  raw: unknown,
  ctx: MapContext,
  event: HostedReview['state'],
): Result<HostedReview> {
  if (!isRecord(raw)) return err(badPayload(ctx.what, 'review is not an object'));
  const id = num(raw, 'id');
  if (id === undefined) return err(badPayload(ctx.what, 'review without an id'));
  const url = str(raw, 'html_url');
  return ok({ id: String(id), state: event, webUrl: url === undefined || url === '' ? null : url });
}

/** An uploaded SSH key. */
export function mapSshKey(raw: unknown, ctx: MapContext): Result<HostedSshKey> {
  if (!isRecord(raw)) return err(badPayload(ctx.what, 'key is not an object'));
  const id = num(raw, 'id');
  if (id === undefined) return err(badPayload(ctx.what, 'key without an id'));
  return ok({ id: String(id), title: str(raw, 'title') ?? '' });
}

/** A pull request template from its file name and text. */
export function mapTemplate(name: string, body: string): HostedPrTemplate {
  return { name, body };
}
