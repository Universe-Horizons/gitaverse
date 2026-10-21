/**
 * Pure mappers from the Bitbucket Data Center REST 1.0 JSON model to the `Hosted*` records.
 * They throw {@link MalformedResponse} on a missing required field; the provider converts that
 * into `Err(Io)`.
 */
import type {
  HostedCiCheck,
  HostedCiState,
  HostedCiStatus,
  HostedPrSide,
  HostedPrState,
  HostedPullRequest,
  HostedRepo,
  HostedRepoId,
  HostedReviewState,
  HostedUser,
} from './ports.js';
import { stripUserinfo } from './urls.js';
import {
  MalformedResponse,
  asRec,
  optBool,
  optNum,
  optStr,
  reqArr,
  reqNum,
  reqRec,
  reqStr,
  toSeconds,
  type Rec,
} from './util.js';

/** Where the server lives; needed for ids and fallback links. */
export interface MapContext {
  /** Host (with port) as the account knows it. */
  readonly host: string;
  /** Server root URL without trailing slash. */
  readonly root: string;
}

/** A user plus the slug the REST paths need. */
export interface DcUser extends HostedUser {
  readonly slug: string;
}

/** A `user` JSON object (`name`, `slug`, `displayName`). */
export function mapUser(raw: unknown, ctx: MapContext, what = 'user'): DcUser {
  const u = reqRec(raw, what);
  const login = optStr(u, 'name') ?? optStr(u, 'slug') ?? optStr(u, 'emailAddress');
  if (login === undefined || login.length === 0)
    throw new MalformedResponse(`${what}.name is missing`);
  const display = optStr(u, 'displayName');
  const avatar = absoluteUrl(optStr(u, 'avatarUrl'), ctx.root);
  return {
    login,
    slug: optStr(u, 'slug') ?? login,
    ...(display === undefined || display === '' ? {} : { name: display }),
    ...(avatar === undefined ? {} : { avatarUrl: avatar }),
  };
}

function absoluteUrl(url: string | undefined, root: string): string | undefined {
  if (url === undefined || url === '') return undefined;
  if (/^https?:\/\//i.test(url)) return url;
  return url.startsWith('/') ? `${root}${url}` : undefined;
}

function selfLink(r: Rec): string | undefined {
  const links = asRec(r['links']);
  const self = links?.['self'];
  if (!Array.isArray(self)) return undefined;
  for (const l of self) {
    const href = optStr(asRec(l), 'href');
    if (href !== undefined && /^https?:\/\//i.test(href)) return href;
  }
  return undefined;
}

function cloneLink(r: Rec, names: readonly string[]): string | undefined {
  const clone = asRec(r['links'])?.['clone'];
  if (!Array.isArray(clone)) return undefined;
  for (const n of names) {
    for (const l of clone) {
      const o = asRec(l);
      if (optStr(o, 'name')?.toLowerCase() === n) {
        const href = optStr(o, 'href');
        if (href !== undefined && href.length > 0) return href;
      }
    }
  }
  return undefined;
}

/** `repository` JSON to its id. */
export function mapRepoId(raw: unknown, ctx: MapContext, what = 'repository'): HostedRepoId {
  const r = reqRec(raw, what);
  const project = reqRec(r['project'], `${what}.project`);
  return {
    host: ctx.host,
    owner: reqStr(project, 'key', `${what}.project`),
    name: reqStr(r, 'slug', what),
  };
}

/** `repository` JSON to a {@link HostedRepo}; the default branch is filled in by the caller. */
export function mapRepo(raw: unknown, ctx: MapContext): HostedRepo {
  const r = reqRec(raw, 'repository');
  const id = mapRepoId(r, ctx);
  const origin = r['origin'];
  const webSelf = selfLink(r);
  const web =
    webSelf === undefined
      ? `${ctx.root}/projects/${encodeURIComponent(id.owner)}/repos/${encodeURIComponent(id.name)}`
      : webSelf.replace(/\/browse\/?$/, '');
  const http =
    cloneLink(r, ['http', 'https']) ??
    `${ctx.root}/scm/${encodeURIComponent(id.owner.toLowerCase())}/${encodeURIComponent(id.name)}.git`;
  const ssh = cloneLink(r, ['ssh']);
  return {
    id,
    description: optStr(r, 'description') ?? '',
    // A repository is public only when it says so itself; the project flag alone does not open it.
    private: optBool(r, 'public') !== true,
    fork: origin !== undefined && origin !== null,
    parent: asRec(origin) === undefined ? null : mapRepoId(origin, ctx, 'repository.origin'),
    defaultBranch: null,
    webUrl: web,
    httpsCloneUrl: stripUserinfo(http),
    sshCloneUrl: ssh === undefined ? null : stripUserinfo(ssh),
    // Data Center does not report a repository update time.
    updatedAt: 0,
  };
}

const prStates: Readonly<Record<string, HostedPrState>> = {
  OPEN: 'open',
  MERGED: 'merged',
  DECLINED: 'closed',
};

function branchName(ref: Rec, what: string): string {
  const display = optStr(ref, 'displayId');
  if (display !== undefined && display.length > 0) return display;
  const id = reqStr(ref, 'id', what);
  return id.replace(/^refs\/(?:heads|tags)\//, '');
}

function mapSide(raw: unknown, ctx: MapContext, what: string): HostedPrSide {
  const ref = reqRec(raw, what);
  const repoRaw = ref['repository'];
  let repo: HostedRepoId | null = null;
  let cloneUrl: string | null = null;
  if (asRec(repoRaw) !== undefined) {
    repo = mapRepoId(repoRaw, ctx, `${what}.repository`);
    const clone = cloneLink(reqRec(repoRaw, `${what}.repository`), ['http', 'https']);
    cloneUrl = clone === undefined ? null : stripUserinfo(clone);
  }
  return { ref: branchName(ref, what), sha: reqStr(ref, 'latestCommit', what), repo, cloneUrl };
}

/** Aggregates reviewer states: any NEEDS_WORK wins, then all-approved. */
export function reviewStateOf(reviewers: readonly unknown[]): HostedReviewState {
  if (reviewers.length === 0) return 'none';
  let approved = 0;
  for (const rv of reviewers) {
    const status = optStr(asRec(rv), 'status');
    if (status === 'NEEDS_WORK') return 'changesRequested';
    if (status === 'APPROVED' || optBool(asRec(rv), 'approved') === true) approved++;
  }
  return approved === reviewers.length ? 'approved' : 'reviewRequired';
}

/** `properties.mergeResult.outcome`: `CLEAN` true, `CONFLICTED` false, otherwise unknown. */
export function mergeableOf(props: Rec | undefined): boolean | null {
  const outcome = optStr(asRec(props?.['mergeResult']), 'outcome');
  if (outcome === 'CLEAN') return true;
  if (outcome === 'CONFLICTED') return false;
  return null;
}

/** `pull request` JSON to a {@link HostedPullRequest}. */
export function mapPullRequest(raw: unknown, ctx: MapContext): HostedPullRequest {
  const p = reqRec(raw, 'pullRequest');
  const number = reqNum(p, 'id', 'pullRequest');
  if (!Number.isSafeInteger(number) || number <= 0) throw new MalformedResponse('pullRequest.id');
  const state = prStates[reqStr(p, 'state', 'pullRequest')];
  if (state === undefined) throw new MalformedResponse('pullRequest.state');
  const from = mapSide(p['fromRef'], ctx, 'pullRequest.fromRef');
  const to = mapSide(p['toRef'], ctx, 'pullRequest.toRef');
  const author = mapUser(
    reqRec(p['author'], 'pullRequest.author')['user'],
    ctx,
    'pullRequest.author.user',
  );
  const reviewersRaw =
    p['reviewers'] === undefined ? [] : reqArr(p['reviewers'], 'pullRequest.reviewers');
  const reviewers = reviewersRaw.map((r) =>
    stripSlug(mapUser(reqRec(r, 'reviewer')['user'], ctx, 'reviewer.user')),
  );
  const created = toSeconds(optNum(p, 'createdDate'));
  const updated = toSeconds(optNum(p, 'updatedDate'));
  const closed = optNum(p, 'closedDate');
  const web = selfLink(p);
  const key = encodeURIComponent(to.repo?.owner ?? '');
  return {
    number,
    title: reqStr(p, 'title', 'pullRequest'),
    body: optStr(p, 'description') ?? '',
    state,
    draft: optBool(p, 'draft') === true,
    author: stripSlug(author),
    webUrl:
      web ??
      `${ctx.root}/projects/${key}/repos/${encodeURIComponent(to.repo?.name ?? '')}/pull-requests/${number}`,
    head: from,
    base: to,
    // Data Center keeps the source commit under this ref in the target repository.
    checkoutRef: `refs/pull-requests/${number}/from`,
    labels: [],
    assignees: [],
    reviewers,
    reviewState: reviewStateOf(reviewersRaw),
    mergeable: state === 'open' ? mergeableOf(asRec(p['properties'])) : null,
    createdAt: created,
    updatedAt: updated === 0 ? created : updated,
    mergedAt: state === 'merged' ? toSeconds(closed ?? optNum(p, 'updatedDate')) : null,
  };
}

function stripSlug(u: DcUser): HostedUser {
  return {
    login: u.login,
    ...(u.name === undefined ? {} : { name: u.name }),
    ...(u.avatarUrl === undefined ? {} : { avatarUrl: u.avatarUrl }),
  };
}

const ciStates: Readonly<Record<string, HostedCiState>> = {
  SUCCESSFUL: 'success',
  FAILED: 'failure',
  INPROGRESS: 'pending',
};

/** Build state of the build-status API to the port's CI state. */
export function ciStateOf(state: string | undefined): HostedCiState {
  return (state === undefined ? undefined : ciStates[state]) ?? 'error';
}

/** One build status entry. */
export function mapCiCheck(raw: unknown): HostedCiCheck {
  const s = reqRec(raw, 'buildStatus');
  const name = optStr(s, 'name') ?? optStr(s, 'key');
  if (name === undefined || name.length === 0) throw new MalformedResponse('buildStatus.name');
  const description = optStr(s, 'description');
  const url = optStr(s, 'url');
  return {
    name,
    state: ciStateOf(optStr(s, 'state')),
    url: url !== undefined && /^https?:\/\//i.test(url) ? url : null,
    ...(description === undefined || description === '' ? {} : { description }),
  };
}

/** Failure beats error beats pending beats success; no checks is `none`. */
export function combineCi(checks: readonly HostedCiCheck[]): HostedCiState {
  if (checks.length === 0) return 'none';
  for (const s of ['failure', 'error', 'pending'] as const) {
    if (checks.some((c) => c.state === s)) return s;
  }
  return 'success';
}

/** Combined status of a commit. */
export function buildCiStatus(
  sha: string,
  checks: readonly HostedCiCheck[],
  url: string,
): HostedCiStatus {
  return { sha, state: combineCi(checks), checks, url };
}
