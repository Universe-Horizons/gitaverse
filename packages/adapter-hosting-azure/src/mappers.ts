/** Pure mappers from Azure DevOps REST JSON to the hosting port records. */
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
} from './hosting-types.js';
import {
  asArray,
  asObject,
  bool,
  htmlToText,
  isoSeconds,
  num,
  obj,
  objects,
  str,
  type JsonObject,
} from './json.js';
import { parseAzureRemotePath, projectUrl, repoWebUrl, type AzureLocation } from './remote-path.js';

/** The facts about a connection the mappers need. */
export interface MapEnv {
  /** Host written into repository ids (`dev.azure.com` or the server host). */
  readonly host: string;
  /** API root without the collection (`https://dev.azure.com` or `baseUrl`). */
  readonly root: string;
}

const zeroOid = '0'.repeat(40);

/** `refs/heads/main` to `main`; other names are returned unchanged. */
export function branchName(ref: string): string {
  return ref.startsWith('refs/heads/') ? ref.slice('refs/heads/'.length) : ref;
}

/** Removes the `user@` part Azure puts into clone URLs. */
export function stripUserInfo(url: string): string {
  try {
    const u = new URL(url);
    u.username = '';
    u.password = '';
    return u.toString();
  } catch (e: unknown) {
    if (e instanceof TypeError) return url;
    throw e;
  }
}

/** The user a graph/identity object describes (`uniqueName` is the sign-in name). */
export function mapUser(o: JsonObject | undefined): HostedUser | undefined {
  if (o === undefined) return undefined;
  const login = str(o, 'uniqueName') ?? str(o, 'mailAddress') ?? str(o, 'displayName');
  if (login === undefined || login === '') return undefined;
  const name = str(o, 'displayName');
  const avatar = str(o, 'imageUrl');
  return {
    login,
    ...(name !== undefined && name !== login ? { name } : {}),
    ...(avatar === undefined ? {} : { avatarUrl: avatar }),
  };
}

const unknownUser: HostedUser = { login: 'unknown' };

/** Parses a work item identity field (object in 7.x, `Name <login>` string in older payloads). */
export function mapIdentityField(value: unknown): HostedUser | undefined {
  const o = asObject(value);
  if (o !== undefined) return mapUser(o);
  if (typeof value === 'string' && value.trim() !== '') {
    const m = /^(.*?)\s*<([^>]+)>$/.exec(value.trim());
    if (m?.[2] !== undefined) {
      const name = (m[1] ?? '').trim();
      return { login: m[2], ...(name === '' ? {} : { name }) };
    }
    return { login: value.trim() };
  }
  return undefined;
}

/** Maps a `GitRepository`; `org` is the organisation (collection) the listing came from. */
export function mapRepo(json: JsonObject, org: string, env: MapEnv): HostedRepo | undefined {
  const name = str(json, 'name');
  const projectObj = obj(json, 'project');
  const project = str(projectObj, 'name');
  if (name === undefined || project === undefined) return undefined;
  const id: HostedRepoId = { host: env.host, owner: `${org}/${project}`, name };
  const loc: AzureLocation = {
    collectionUrl: `${env.root.replace(/\/+$/, '')}/${encodeURIComponent(org)}`,
    org,
    project,
    repo: name,
  };
  const remote = str(json, 'remoteUrl');
  const parentJson = obj(json, 'parentRepository');
  let parent: HostedRepoId | null = null;
  if (parentJson !== undefined) {
    const pName = str(parentJson, 'name');
    const pProject = str(obj(parentJson, 'project'), 'name');
    const fromUrl = remoteToId(str(parentJson, 'remoteUrl'), env);
    if (fromUrl !== undefined) parent = fromUrl;
    else if (pName !== undefined && pProject !== undefined) {
      parent = { host: env.host, owner: `${org}/${pProject}`, name: pName };
    }
  }
  const defaultBranch = str(json, 'defaultBranch');
  const visibility = str(projectObj, 'visibility');
  const updated = isoSeconds(str(projectObj, 'lastUpdateTime'));
  return {
    id,
    // Azure repositories have no description; the project's is the closest thing.
    description: str(projectObj, 'description') ?? '',
    private: visibility?.toLowerCase() !== 'public',
    fork: bool(json, 'isFork') === true || parentJson !== undefined,
    parent,
    defaultBranch:
      defaultBranch === undefined || defaultBranch === '' ? null : branchName(defaultBranch),
    webUrl: str(json, 'webUrl') ?? repoWebUrl(loc),
    httpsCloneUrl: remote === undefined ? repoWebUrl(loc) : stripUserInfo(remote),
    sshCloneUrl: str(json, 'sshUrl') ?? null,
    updatedAt: updated,
  };
}

/** The repository id a clone URL names (HTTPS or SSH), or `undefined`. */
export function remoteToId(remote: string | undefined, env: MapEnv): HostedRepoId | undefined {
  if (remote === undefined) return undefined;
  try {
    const u = new URL(remote);
    const path = u.pathname.replace(/\.git$/, '');
    const parsed = parseAzureRemotePath({
      host: u.host,
      path,
      scheme: u.protocol === 'ssh:' ? 'ssh' : u.protocol === 'http:' ? 'http' : 'https',
    });
    return parsed === undefined
      ? undefined
      : { ...parsed, host: parsed.host === 'dev.azure.com' ? env.host : parsed.host };
  } catch (e: unknown) {
    if (e instanceof TypeError) return undefined;
    throw e;
  }
}

function prState(status: string | undefined): HostedPrState {
  switch (status) {
    case 'completed':
      return 'merged';
    case 'abandoned':
      return 'closed';
    case undefined:
    default:
      return 'open';
  }
}

/**
 * Review state from votes: -10 rejected and -5 waiting for author both ask for changes and win
 * over approvals; 5 (approved with suggestions) and 10 count as approval; reviewers without a
 * vote leave it at `reviewRequired`; no reviewers at all is `none`.
 */
export function reviewStateOf(reviewers: readonly JsonObject[]): HostedReviewState {
  if (reviewers.length === 0) return 'none';
  let approved = false;
  for (const r of reviewers) {
    const vote = num(r, 'vote') ?? 0;
    if (vote < 0) return 'changesRequested';
    if (vote > 0) approved = true;
  }
  return approved ? 'approved' : 'reviewRequired';
}

function mergeable(status: string | undefined): boolean | null {
  switch (status) {
    case 'succeeded':
      return true;
    case 'conflicts':
    case 'failure':
    case 'rejectedByPolicy':
      return false;
    case undefined:
    default:
      return null;
  }
}

function commitId(json: JsonObject, key: string): string {
  return str(obj(json, key), 'commitId') ?? zeroOid;
}

/**
 * Maps a `GitPullRequest` of the repository `base`. The head side names the fork repository
 * when `forkSource` is present; `repo`/`cloneUrl` are `null` when the fork is unresolvable.
 */
export function mapPullRequest(
  json: JsonObject,
  base: AzureLocation,
  env: MapEnv,
): HostedPullRequest | undefined {
  const number = num(json, 'pullRequestId');
  if (number === undefined || !Number.isInteger(number) || number <= 0) return undefined;
  const baseId: HostedRepoId = {
    host: env.host,
    owner: `${base.org}/${base.project}`,
    name: base.repo,
  };
  const repoJson = obj(json, 'repository');
  const baseClone = str(repoJson, 'remoteUrl');
  const baseSide: HostedPrSide = {
    ref: branchName(str(json, 'targetRefName') ?? ''),
    sha: commitId(json, 'lastMergeTargetCommit'),
    repo: baseId,
    cloneUrl: baseClone === undefined ? repoWebUrl(base) : stripUserInfo(baseClone),
  };
  const fork = obj(json, 'forkSource');
  let head: HostedPrSide;
  const headRef = branchName(str(json, 'sourceRefName') ?? '');
  const headSha = commitId(json, 'lastMergeSourceCommit');
  if (fork === undefined) {
    head = { ref: headRef, sha: headSha, repo: baseId, cloneUrl: baseSide.cloneUrl };
  } else {
    const forkRepo = obj(fork, 'repository');
    const forkRemote = str(forkRepo, 'remoteUrl');
    const forkId =
      remoteToId(forkRemote, env) ??
      (str(forkRepo, 'name') !== undefined && str(obj(forkRepo, 'project'), 'name') !== undefined
        ? {
            host: env.host,
            owner: `${base.org}/${str(obj(forkRepo, 'project'), 'name') ?? ''}`,
            name: str(forkRepo, 'name') ?? '',
          }
        : undefined);
    head = {
      ref: headRef,
      sha: headSha,
      repo: forkId ?? null,
      cloneUrl: forkRemote === undefined ? null : stripUserInfo(forkRemote),
    };
  }
  const reviewerObjs = objects(json, 'reviewers');
  const status = str(json, 'status');
  const state = prState(status);
  const labels: string[] = [];
  for (const l of objects(json, 'labels')) {
    const n = str(l, 'name');
    if (n !== undefined && bool(l, 'active') !== false) labels.push(n);
  }
  const reviewers: HostedUser[] = [];
  for (const r of reviewerObjs) {
    if (bool(r, 'isContainer') === true) continue;
    const u = mapUser(r);
    if (u !== undefined) reviewers.push(u);
  }
  return {
    number,
    title: str(json, 'title') ?? '',
    body: str(json, 'description') ?? '',
    state,
    draft: bool(json, 'isDraft') === true,
    author: mapUser(obj(json, 'createdBy')) ?? unknownUser,
    webUrl: `${repoWebUrl(base)}/pullrequest/${number}`,
    head,
    base: baseSide,
    // Azure's `refs/pull/<n>/merge` is a merge commit, not the head, so there is no checkout ref.
    labels,
    assignees: [],
    reviewers,
    reviewState: reviewStateOf(reviewerObjs),
    mergeable: state === 'open' ? mergeable(str(json, 'mergeStatus')) : null,
    createdAt: isoSeconds(str(json, 'creationDate')),
    updatedAt: isoSeconds(str(json, 'closedDate') ?? str(json, 'creationDate')),
    mergedAt: state === 'merged' ? isoSeconds(str(json, 'closedDate')) : null,
  };
}

const closedCategories: ReadonlySet<string> = new Set(['completed', 'resolved', 'removed']);
const closedStates: ReadonlySet<string> = new Set([
  'closed',
  'done',
  'removed',
  'resolved',
  'completed',
]);

/** Whether a work item state counts as closed (state category first, then well-known names). */
export function isClosedState(state: string | undefined, category: string | undefined): boolean {
  if (category !== undefined) return closedCategories.has(category.toLowerCase());
  return state !== undefined && closedStates.has(state.toLowerCase());
}

/** Splits `System.Tags` (`a; b;c`) into trimmed, non-empty, de-duplicated tags. */
export function splitTags(tags: string | undefined): readonly string[] {
  if (tags === undefined) return [];
  return [
    ...new Set(
      tags
        .split(';')
        .map((t) => t.trim())
        .filter((t) => t !== ''),
    ),
  ];
}

/** Maps a work item (`fields` bag) of `project` to an issue; `undefined` for other projects. */
export function mapWorkItem(json: JsonObject, project: AzureLocation): HostedIssue | undefined {
  const id = num(json, 'id');
  const fields = obj(json, 'fields');
  if (id === undefined || !Number.isInteger(id) || id <= 0 || fields === undefined)
    return undefined;
  const teamProject = str(fields, 'System.TeamProject');
  if (teamProject !== undefined && teamProject.toLowerCase() !== project.project.toLowerCase()) {
    return undefined;
  }
  const assignee = mapIdentityField(fields['System.AssignedTo']);
  return {
    number: id,
    key: `#${id}`,
    title: str(fields, 'System.Title') ?? '',
    body: htmlToText(str(fields, 'System.Description') ?? ''),
    state: isClosedState(str(fields, 'System.State'), str(fields, 'System.StateCategory'))
      ? 'closed'
      : 'open',
    author: mapIdentityField(fields['System.CreatedBy']) ?? unknownUser,
    webUrl: `${projectUrl(project)}/_workitems/edit/${id}`,
    labels: splitTags(str(fields, 'System.Tags')),
    assignees: assignee === undefined ? [] : [assignee],
    createdAt: isoSeconds(str(fields, 'System.CreatedDate')),
    updatedAt: isoSeconds(str(fields, 'System.ChangedDate')),
  };
}

function statusState(state: string | undefined): HostedCiState | undefined {
  switch (state) {
    case 'succeeded':
      return 'success';
    case 'failed':
      return 'failure';
    case 'error':
      return 'error';
    case 'pending':
      return 'pending';
    case undefined:
    default:
      return undefined; // notSet, notApplicable
  }
}

/** One Git commit status of `GET …/commits/<sha>/statuses`, newest first; `undefined` to skip. */
export function mapCommitStatus(json: JsonObject): HostedCiCheck | undefined {
  const state = statusState(str(json, 'state'));
  if (state === undefined) return undefined;
  const context = obj(json, 'context');
  const genre = str(context, 'genre');
  const cname = str(context, 'name') ?? 'status';
  const description = str(json, 'description');
  return {
    name: genre === undefined || genre === '' ? cname : `${genre}/${cname}`,
    state,
    url: str(json, 'targetUrl') ?? null,
    ...(description === undefined || description === '' ? {} : { description }),
  };
}

/** One build of `GET _apis/build/builds`. */
export function mapBuild(json: JsonObject): HostedCiCheck | undefined {
  const status = str(json, 'status');
  const result = str(json, 'result');
  const name = str(obj(json, 'definition'), 'name') ?? str(json, 'buildNumber');
  if (name === undefined) return undefined;
  let state: HostedCiState;
  if (status === 'completed') {
    switch (result) {
      case 'succeeded':
        state = 'success';
        break;
      case 'failed':
      case 'partiallySucceeded':
        state = 'failure';
        break;
      case undefined:
      default:
        state = 'error'; // canceled, none
    }
  } else {
    state = 'pending'; // notStarted, inProgress, postponed, cancelling
  }
  const link = str(obj(obj(json, '_links'), 'web'), 'href');
  const number = str(json, 'buildNumber');
  return {
    name: `build/${name}`,
    state,
    url: link ?? null,
    ...(number === undefined ? {} : { description: `Build ${number}` }),
  };
}

/** Combines checks: failure > error > pending > success; no checks is `none`. */
export function combineCi(checks: readonly HostedCiCheck[]): HostedCiState {
  if (checks.length === 0) return 'none';
  for (const s of ['failure', 'error', 'pending'] as const) {
    if (checks.some((c) => c.state === s)) return s;
  }
  return 'success';
}

/** Builds the CI status record. */
export function buildCiStatus(
  sha: string,
  checks: readonly HostedCiCheck[],
  url: string | null,
): HostedCiStatus {
  return { sha, state: combineCi(checks), checks, url };
}

/** The array under `value` of a collection response (`{ count, value: [...] }`). */
export function valueObjects(json: unknown): readonly JsonObject[] {
  const o = asObject(json);
  const out: JsonObject[] = [];
  for (const e of asArray(o?.['value'])) {
    const x = asObject(e);
    if (x !== undefined) out.push(x);
  }
  return out;
}
