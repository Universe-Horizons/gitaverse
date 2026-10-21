/** Pure mappers from GitLab JSON payloads to the `Hosted*` records. */
import { err, ok, type Result } from '@git-averse/kernel';

import { gitlabError } from './errors.js';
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
  HostedReviewState,
  HostedUser,
} from './provider-types.js';
import { splitFullPath } from './urls.js';

/** A JSON object. */
export type Json = Readonly<Record<string, unknown>>;

/** Thrown by the readers; the mappers' callers turn it into `ParseError`. */
export class PayloadError extends Error {}

/** `x` as an object, or `undefined`. */
export function asObject(x: unknown): Json | undefined {
  return typeof x === 'object' && x !== null && !Array.isArray(x)
    ? (x as Json) // non-null, non-array object checked above
    : undefined;
}

/** `x` as an array (elements untouched), or `undefined`. */
export function asArray(x: unknown): readonly unknown[] | undefined {
  return Array.isArray(x)
    ? (x as readonly unknown[]) // Array.isArray checked
    : undefined;
}

function reqObject(x: unknown, what: string): Json {
  const o = asObject(x);
  if (o === undefined) throw new PayloadError(`${what} is not an object`);
  return o;
}

function optStr(o: Json, k: string): string | undefined {
  const v = o[k];
  return typeof v === 'string' ? v : undefined;
}

function reqStr(o: Json, k: string): string {
  const v = optStr(o, k);
  if (v === undefined) throw new PayloadError(`missing string field ${k}`);
  return v;
}

function reqInt(o: Json, k: string): number {
  const v = o[k];
  if (typeof v !== 'number' || !Number.isSafeInteger(v))
    throw new PayloadError(`missing integer field ${k}`);
  return v;
}

/** Unix seconds of an ISO-8601 timestamp; `fallback` when absent or malformed. */
export function seconds(value: unknown, fallback: number | null): number | null {
  if (typeof value !== 'string') return fallback;
  const ms = Date.parse(value);
  return Number.isNaN(ms) ? fallback : Math.floor(ms / 1000);
}

/** Runs a mapper, turning payload problems into `Err(ParseError)`. */
export function mapped<T>(what: string, fn: () => T): Result<T> {
  try {
    return ok(fn());
  } catch (e) {
    if (e instanceof PayloadError) {
      return err(
        gitlabError('ParseError', 'badPayload', `Unexpected GitLab ${what}: ${e.message}.`, {
          what,
        }),
      );
    }
    throw e;
  }
}

/** A user payload. */
export function mapUser(x: unknown): HostedUser {
  const o = reqObject(x, 'user');
  const name = optStr(o, 'name');
  const avatar = optStr(o, 'avatar_url');
  return {
    login: reqStr(o, 'username'),
    ...(name === undefined || name === '' ? {} : { name }),
    ...(avatar === undefined || avatar === '' ? {} : { avatarUrl: avatar }),
  };
}

/** A possibly absent user (deleted accounts): a placeholder instead of failing the listing. */
function mapAuthor(x: unknown): HostedUser {
  return asObject(x) === undefined ? { login: 'ghost' } : mapUser(x);
}

function users(x: unknown): HostedUser[] {
  return (asArray(x) ?? []).filter((u) => asObject(u) !== undefined).map(mapUser);
}

/** Label names (plain strings, or detailed label objects). */
function labels(x: unknown): string[] {
  const out: string[] = [];
  for (const l of asArray(x) ?? []) {
    if (typeof l === 'string') out.push(l);
    else {
      const name = optStr(asObject(l) ?? {}, 'name');
      if (name !== undefined) out.push(name);
    }
  }
  return out;
}

/** A project payload; `host` is the connection's host. */
export function mapRepo(x: unknown, host: string): HostedRepo {
  const o = reqObject(x, 'project');
  const full = reqStr(o, 'path_with_namespace');
  const id = splitFullPath(host, full);
  if (id === undefined) throw new PayloadError(`project path ${full} has no namespace`);
  const parentFull = optStr(asObject(o['forked_from_project']) ?? {}, 'path_with_namespace');
  const parent = parentFull === undefined ? undefined : splitFullPath(host, parentFull);
  const ssh = optStr(o, 'ssh_url_to_repo');
  const branch = optStr(o, 'default_branch');
  return {
    id,
    description: optStr(o, 'description') ?? '',
    private: optStr(o, 'visibility') !== 'public',
    fork: o['forked_from_project'] !== undefined && o['forked_from_project'] !== null,
    parent: parent ?? null,
    defaultBranch: branch === undefined || branch === '' ? null : branch,
    webUrl: reqStr(o, 'web_url'),
    httpsCloneUrl: reqStr(o, 'http_url_to_repo'),
    sshCloneUrl: ssh === undefined || ssh === '' ? null : ssh,
    updatedAt:
      seconds(o['last_activity_at'], null) ??
      seconds(o['updated_at'], null) ??
      seconds(o['created_at'], 0) ??
      0,
  };
}

/** Maps a list payload with `item`; the first bad element fails the whole page. */
export function mapList<T>(x: unknown, what: string, item: (e: unknown) => T): Result<T[]> {
  const list = asArray(x);
  if (list === undefined) {
    return err(
      gitlabError('ParseError', 'badPayload', `Unexpected GitLab ${what}: not a list.`, { what }),
    );
  }
  return mapped(what, () => list.map(item));
}

// ---------------------------------------------------------------------------------------------
// Merge requests
// ---------------------------------------------------------------------------------------------

/** The head side's repository, resolved by the caller. */
export interface ResolvedSource {
  readonly repo: HostedRepoId | null;
  readonly cloneUrl: string | null;
}

/** What `mapMergeRequest` needs besides the payload. */
export interface MrContext {
  /** The base (target) repository. */
  readonly base: HostedRepoId;
  /** Its clone URL (`<web>/<path>.git`). */
  readonly baseCloneUrl: string;
  /** Source repository of a fork MR (`source_project_id` differs from the target). */
  readonly source?: ResolvedSource;
  /** Approvals, when fetched (`approved_by`, `approvals_left`). */
  readonly approvals?: Json;
}

/** A `Map`, not an object literal: a payload `state` of `toString` must not hit the prototype. */
const stateOf: ReadonlyMap<string, HostedPrState> = new Map([
  ['opened', 'open'],
  ['locked', 'open'],
  ['closed', 'closed'],
  ['merged', 'merged'],
]);

/** The `source_project_id` of a merge request payload when it differs from the target's. */
export function forkSourceId(x: unknown): number | undefined {
  const o = asObject(x);
  const source = o?.['source_project_id'];
  const target = o?.['target_project_id'];
  return typeof source === 'number' && source !== target ? source : undefined;
}

/** `Draft:` / `[Draft]` / `(Draft)` / `WIP:` prefixes GitLab keeps in the title of drafts. */
const draftPrefix = /^\s*(?:\[draft\]|\(draft\)|draft:|\[wip\]|wip:)\s*/i;

/** The review state from the payload's merge status and the approvals. */
export function reviewStateOf(o: Json, approvals: Json | undefined): HostedReviewState {
  const detailed = optStr(o, 'detailed_merge_status');
  if (detailed === 'requested_changes') return 'changesRequested';
  const by = asArray(approvals?.['approved_by']) ?? [];
  const left = approvals?.['approvals_left'];
  if (by.length > 0 && (typeof left !== 'number' || left <= 0)) return 'approved';
  if (detailed === 'not_approved' || (by.length > 0 && typeof left === 'number' && left > 0)) {
    return 'reviewRequired';
  }
  return 'none';
}

/** `true`: can merge now; `false`: blocked; `null`: unknown or still being computed. */
export function mergeableOf(o: Json): boolean | null {
  const detailed = optStr(o, 'detailed_merge_status');
  if (detailed !== undefined) {
    if (detailed === 'mergeable') return true;
    if (['checking', 'unchecked', 'preparing', 'approvals_syncing'].includes(detailed)) return null;
    return false;
  }
  if (o['has_conflicts'] === true) return false;
  switch (optStr(o, 'merge_status')) {
    case 'can_be_merged':
      return true;
    case 'cannot_be_merged':
      return false;
    case undefined:
    default:
      return null;
  }
}

/** A merge request payload. */
export function mapMergeRequest(x: unknown, c: MrContext): HostedPullRequest {
  const o = reqObject(x, 'merge request');
  const number = reqInt(o, 'iid');
  const state = stateOf.get(reqStr(o, 'state')) ?? 'open';
  const draft = o['draft'] === true || o['work_in_progress'] === true;
  const rawTitle = reqStr(o, 'title');
  const diffRefs = asObject(o['diff_refs']) ?? {};
  const sameProject = forkSourceId(o) === undefined;
  const source: ResolvedSource = sameProject
    ? { repo: c.base, cloneUrl: c.baseCloneUrl }
    : (c.source ?? { repo: null, cloneUrl: null });
  const head: HostedPrSide = {
    ref: reqStr(o, 'source_branch'),
    sha: optStr(o, 'sha') ?? optStr(diffRefs, 'head_sha') ?? '',
    repo: source.repo,
    cloneUrl: source.cloneUrl,
  };
  const base: HostedPrSide = {
    ref: reqStr(o, 'target_branch'),
    sha: optStr(diffRefs, 'start_sha') ?? optStr(diffRefs, 'base_sha') ?? '',
    repo: c.base,
    cloneUrl: c.baseCloneUrl,
  };
  return {
    number,
    title: draft ? rawTitle.replace(draftPrefix, '') : rawTitle,
    body: optStr(o, 'description') ?? '',
    state,
    draft,
    author: mapAuthor(o['author']),
    webUrl: reqStr(o, 'web_url'),
    head,
    base,
    checkoutRef: `refs/merge-requests/${number}/head`,
    labels: labels(o['labels']),
    assignees: users(o['assignees']),
    reviewers: users(o['reviewers']),
    reviewState: reviewStateOf(o, c.approvals),
    mergeable: state === 'open' ? mergeableOf(o) : null,
    createdAt: seconds(o['created_at'], 0) ?? 0,
    updatedAt: seconds(o['updated_at'], 0) ?? 0,
    mergedAt: seconds(o['merged_at'], null),
  };
}

// ---------------------------------------------------------------------------------------------
// Issues
// ---------------------------------------------------------------------------------------------

/** An issue payload. */
export function mapIssue(x: unknown): HostedIssue {
  const o = reqObject(x, 'issue');
  const number = reqInt(o, 'iid');
  return {
    number,
    key: `#${number}`,
    title: reqStr(o, 'title'),
    body: optStr(o, 'description') ?? '',
    state: optStr(o, 'state') === 'closed' ? 'closed' : 'open',
    author: mapAuthor(o['author']),
    webUrl: reqStr(o, 'web_url'),
    labels: labels(o['labels']),
    assignees: users(o['assignees']),
    createdAt: seconds(o['created_at'], 0) ?? 0,
    updatedAt: seconds(o['updated_at'], 0) ?? 0,
  };
}

// ---------------------------------------------------------------------------------------------
// CI
// ---------------------------------------------------------------------------------------------

/** GitLab job and pipeline statuses to the CI states; `none` for ones that report nothing. */
export function ciStateOf(status: string): HostedCiState {
  switch (status) {
    case 'success':
      return 'success';
    case 'failed':
      return 'failure';
    case 'canceled':
    case 'canceling':
      return 'error';
    case 'created':
    case 'pending':
    case 'running':
    case 'preparing':
    case 'waiting_for_resource':
    case 'waiting_for_callback':
    case 'scheduled':
      return 'pending';
    default:
      // skipped, manual, and anything a newer GitLab invents: no verdict.
      return 'none';
  }
}

/** One commit status; a failure the job allows (`allow_failure`) is a warning, not a failure. */
export function mapCheck(x: unknown): { check: HostedCiCheck; allowedFailure: boolean } {
  const o = reqObject(x, 'commit status');
  const status = reqStr(o, 'status');
  const allowed = o['allow_failure'] === true && status === 'failed';
  const url = optStr(o, 'target_url');
  const description = optStr(o, 'description');
  const state = allowed ? 'error' : ciStateOf(status);
  return {
    allowedFailure: allowed,
    check: {
      name: optStr(o, 'name') ?? optStr(o, 'ref') ?? 'status',
      state,
      url: url === undefined || url === '' ? null : url,
      ...(description === undefined || description === '' ? {} : { description }),
    },
  };
}

/** Combines check states: failure beats error beats pending beats success; none when empty. */
export function combineCi(states: readonly HostedCiState[]): HostedCiState {
  for (const s of ['failure', 'error', 'pending', 'success'] as const) {
    if (states.includes(s)) return s;
  }
  return 'none';
}

/** The commit's CI from its statuses and (when there are none) its latest pipeline. */
export function mapCiStatus(
  sha: string,
  statuses: readonly unknown[],
  pipeline: Json | undefined,
): HostedCiStatus {
  const mappedChecks = statuses.map(mapCheck);
  const checks = mappedChecks.map((m) => m.check);
  const counted = mappedChecks.filter((m) => !m.allowedFailure).map((m) => m.check.state);
  const pipelineUrl = optStr(pipeline ?? {}, 'web_url');
  let state = combineCi(counted);
  if (mappedChecks.length === 0 && pipeline !== undefined) {
    state = ciStateOf(optStr(pipeline, 'status') ?? '');
  }
  return {
    sha,
    state,
    checks,
    url: pipelineUrl === undefined || pipelineUrl === '' ? null : pipelineUrl,
  };
}

// ---------------------------------------------------------------------------------------------
// Templates and diffs
// ---------------------------------------------------------------------------------------------

/** A template: the file name `default` for GitLab's `Default` template. */
export function mapTemplate(key: string, x: unknown): HostedPrTemplate {
  const o = reqObject(x, 'template');
  return { name: key.toLowerCase() === 'default' ? 'default' : key, body: reqStr(o, 'content') };
}

/** Renders a `/changes` entry as a git-style unified diff (older GitLab has no raw diff). */
export function renderChange(x: unknown): string {
  const o = reqObject(x, 'change');
  const oldPath = reqStr(o, 'old_path');
  const newPath = reqStr(o, 'new_path');
  const created = o['new_file'] === true;
  const deleted = o['deleted_file'] === true;
  const renamed = o['renamed_file'] === true && oldPath !== newPath;
  const aMode = optStr(o, 'a_mode') ?? '100644';
  const bMode = optStr(o, 'b_mode') ?? '100644';
  const lines = [`diff --git a/${oldPath} b/${newPath}`];
  if (created) lines.push(`new file mode ${bMode}`);
  else if (deleted) lines.push(`deleted file mode ${aMode}`);
  else if (aMode !== bMode) lines.push(`old mode ${aMode}`, `new mode ${bMode}`);
  if (renamed) lines.push(`rename from ${oldPath}`, `rename to ${newPath}`);
  const diff = optStr(o, 'diff') ?? '';
  if (diff !== '') {
    lines.push(created ? '--- /dev/null' : `--- a/${oldPath}`);
    lines.push(deleted ? '+++ /dev/null' : `+++ b/${newPath}`);
    const body = diff.endsWith('\n') ? diff : `${diff}\n`;
    return `${lines.join('\n')}\n${body}`;
  }
  return `${lines.join('\n')}\n`;
}
