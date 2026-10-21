/** Pull request operations of the Azure DevOps provider (Git REST API 7.1). */
import {
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';

import {
  badResponse,
  clampPerPage,
  decodeSkip,
  encodeSkip,
  invalid,
  isGuid,
  notFound,
  precondition,
  unsupported,
  type AzureApi,
} from './api.js';
import type {
  HostedMergeResult,
  HostedMergeSpec,
  HostedPage,
  HostedPrQuery,
  HostedPrSpec,
  HostedPullRequest,
  HostedRepoId,
  HostedReview,
  HostedReviewSpec,
  HostingProviderPort,
} from './hosting-types.js';
import { asArray, num, obj, objects, str, type JsonObject } from './json.js';
import { mapPullRequest, valueObjects } from './mappers.js';
import { repoApiUrl, repoWebUrl, type AzureLocation } from './remote-path.js';
import { formatFileDiff, type FileChange, type FileChangeKind } from './unified-diff.js';

/** Files a pull request diff may contain before it is refused. */
export const maxDiffFiles = 500;
/** Per-file content limit; larger files are reported as binary. */
export const maxDiffFileBytes = 2 * 1024 * 1024;
/** Total diff size limit. */
export const maxDiffBytes = 32 * 1024 * 1024;
const diffConcurrency = 4;

/** Azure vote values. */
const votes = { approve: 10, requestChanges: -5, reset: 0 } as const;

function validNumber(n: number): Result<number> {
  return Number.isInteger(n) && n > 0
    ? ok(n)
    : err(
        invalid('hosting.azure.prNumber', 'A pull request number must be a positive integer.', {
          number: n,
        }),
      );
}

function statusFilter(state: HostedPrQuery['state']): string {
  switch (state ?? 'open') {
    case 'open':
      return 'active';
    case 'closed':
      return 'abandoned';
    case 'merged':
      return 'completed';
    case 'all':
      return 'all';
  }
}

function sameRepo(a: HostedRepoId, b: AzureLocation): boolean {
  return (
    a.owner.toLowerCase() === `${b.org}/${b.project}`.toLowerCase() &&
    a.name.toLowerCase() === b.repo.toLowerCase()
  );
}

function refName(branch: string): string {
  return branch.startsWith('refs/') ? branch : `refs/heads/${branch}`;
}

/** Runs `fn` over `items` with bounded concurrency, results in input order; stops at the first Err. */
async function mapPool<T, R>(
  items: readonly T[],
  size: number,
  signal: AbortSignal | undefined,
  fn: (item: T) => AsyncResult<R>,
): AsyncResult<readonly R[]> {
  const results: R[] = new Array<R>(items.length);
  let next = 0;
  let failure: Result<never> | undefined;
  const worker = async (): Promise<void> => {
    for (;;) {
      if (failure !== undefined || signal?.aborted === true) return;
      const i = next++;
      const item = items[i];
      if (i >= items.length || item === undefined) return;
      const r = await fn(item);
      if (!r.ok) {
        failure ??= r;
        return;
      }
      results[i] = r.value;
    }
  };
  await Promise.all(Array.from({ length: Math.min(size, items.length) }, worker));
  return failure ?? ok(results);
}

/** Implements `HostingProviderPort['pullRequests']`. */
export function pullRequestApi(api: AzureApi): HostingProviderPort['pullRequests'] {
  const prUrl = (loc: AzureLocation, n: number): string => `${repoApiUrl(loc)}/pullrequests/${n}`;

  const fetchPr = async (
    loc: AzureLocation,
    n: number,
    o: CallOptions,
  ): AsyncResult<HostedPullRequest> => {
    const r = await api.object({ method: 'GET', url: prUrl(loc, n) }, o);
    if (!r.ok) return r;
    const pr = mapPullRequest(r.value, loc, api.env);
    return pr === undefined ? err(badResponse('pull request')) : ok(pr);
  };

  /** The raw head commit and state, for guards. */
  const fetchRaw = async (loc: AzureLocation, n: number, o: CallOptions): AsyncResult<JsonObject> =>
    api.object({ method: 'GET', url: prUrl(loc, n) }, o);

  const list: HostingProviderPort['pullRequests']['list'] = (repo, query, o) =>
    api.scope(o, async (c): AsyncResult<HostedPage<HostedPullRequest>> => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      if (query.assignee !== undefined) {
        return err(
          unsupported(
            'pullRequests.assignee',
            'Azure DevOps pull requests have no assignees; filter by reviewer.',
          ),
        );
      }
      const skip = decodeSkip(query.cursor);
      if (!skip.ok) return skip;
      const perPage = clampPerPage(query.perPage);
      const head =
        query.head === undefined ? undefined : query.head.slice(query.head.lastIndexOf(':') + 1);
      const r = await api.object(
        {
          method: 'GET',
          url: `${repoApiUrl(loc.value)}/pullrequests`,
          query: {
            'searchCriteria.status': statusFilter(query.state),
            'searchCriteria.sourceRefName': head === undefined ? undefined : refName(head),
            'searchCriteria.targetRefName':
              query.base === undefined ? undefined : refName(query.base),
            'searchCriteria.creatorId':
              query.author !== undefined && isGuid(query.author) ? query.author : undefined,
            'searchCriteria.reviewerId':
              query.reviewer !== undefined && isGuid(query.reviewer) ? query.reviewer : undefined,
            $top: perPage + 1,
            $skip: skip.value,
          },
        },
        c,
      );
      if (!r.ok) return r;
      const raw = valueObjects(r.value);
      const pageRaw = raw.slice(0, perPage);
      const items: HostedPullRequest[] = [];
      const needle = query.search?.trim().toLowerCase();
      const author =
        query.author !== undefined && !isGuid(query.author)
          ? query.author.toLowerCase()
          : undefined;
      const reviewer =
        query.reviewer !== undefined && !isGuid(query.reviewer)
          ? query.reviewer.toLowerCase()
          : undefined;
      for (const j of pageRaw) {
        const pr = mapPullRequest(j, loc.value, api.env);
        if (pr === undefined) continue;
        if (needle !== undefined && needle !== '' && !pr.title.toLowerCase().includes(needle))
          continue;
        if (
          author !== undefined &&
          ![pr.author.login, pr.author.name].some((x) => x?.toLowerCase() === author)
        )
          continue;
        if (
          reviewer !== undefined &&
          !pr.reviewers.some((u) => [u.login, u.name].some((x) => x?.toLowerCase() === reviewer))
        )
          continue;
        items.push(pr);
      }
      return ok({
        items,
        nextCursor: raw.length > perPage ? encodeSkip(skip.value + perPage) : null,
      });
    });

  const get: HostingProviderPort['pullRequests']['get'] = (repo, number, o) =>
    api.scope(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      const n = validNumber(number);
      if (!n.ok) return n;
      return fetchPr(loc.value, n.value, c);
    });

  const create = (
    repo: HostedRepoId,
    spec: HostedPrSpec,
    o?: CallOptions,
  ): AsyncResult<HostedPullRequest> =>
    api.scope(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      if (spec.title.trim() === '')
        return err(invalid('hosting.azure.title', 'A pull request needs a title.'));
      if (spec.head.branch.trim() === '' || spec.base.trim() === '') {
        return err(
          invalid('hosting.azure.branches', 'A pull request needs a head and a base branch.'),
        );
      }
      if (spec.assignees.length > 0) {
        return err(
          unsupported(
            'pullRequests.assignees',
            'Azure DevOps pull requests have no assignees; add reviewers instead.',
          ),
        );
      }
      const reviewers: { id: string }[] = [];
      for (const login of spec.reviewers) {
        const id = await api.identityId(loc.value.collectionUrl, loc.value.org, login, c);
        if (!id.ok) return id;
        if (!reviewers.some((r) => r.id === id.value)) reviewers.push({ id: id.value });
      }
      let forkSource: { repository: { id: string } } | undefined;
      const headRepo = spec.head.repo;
      if (headRepo !== undefined && !sameRepo(headRepo, loc.value)) {
        const fl = api.loc(headRepo);
        if (!fl.ok) return fl;
        const fr = await api.object({ method: 'GET', url: repoApiUrl(fl.value) }, c);
        if (!fr.ok) return fr;
        const fid = str(fr.value, 'id');
        if (fid === undefined) return err(badResponse('fork repository'));
        forkSource = { repository: { id: fid } };
      }
      const r = await api.object(
        {
          method: 'POST',
          url: `${repoApiUrl(loc.value)}/pullrequests`,
          json: {
            sourceRefName: refName(spec.head.branch),
            targetRefName: refName(spec.base),
            title: spec.title,
            description: spec.body,
            isDraft: spec.draft,
            ...(reviewers.length === 0 ? {} : { reviewers }),
            ...(spec.labels.length === 0 ? {} : { labels: spec.labels.map((name) => ({ name })) }),
            ...(forkSource === undefined ? {} : { forkSource }),
          },
        },
        c,
      );
      if (!r.ok) return r;
      const pr = mapPullRequest(r.value, loc.value, api.env);
      return pr === undefined ? err(badResponse('pull request')) : ok(pr);
    });

  const merge = (
    repo: HostedRepoId,
    number: number,
    spec: HostedMergeSpec,
    o?: CallOptions,
  ): AsyncResult<HostedMergeResult> =>
    api.scope<HostedMergeResult>(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      const n = validNumber(number);
      if (!n.ok) return n;
      const cur = await fetchRaw(loc.value, n.value, c);
      if (!cur.ok) return cur;
      const status = str(cur.value, 'status');
      if (status !== 'active') {
        return err(
          precondition('notOpen', 'The pull request is not open.', { state: status ?? 'unknown' }),
        );
      }
      if (cur.value['isDraft'] === true)
        return err(precondition('draft', 'A draft pull request cannot be merged.'));
      const head = str(obj(cur.value, 'lastMergeSourceCommit'), 'commitId');
      if (head === undefined) return err(badResponse('pull request head'));
      const expected = spec.expectedHeadSha?.toLowerCase();
      if (
        expected !== undefined &&
        expected !== '' &&
        !head.toLowerCase().startsWith(expected) &&
        !expected.startsWith(head.toLowerCase())
      ) {
        return err(
          precondition('headChanged', 'The pull request head moved since it was reviewed.', {
            expected: spec.expectedHeadSha,
            actual: head,
          }),
        );
      }
      const title = spec.title ?? str(cur.value, 'title') ?? '';
      const message =
        spec.message === undefined
          ? undefined
          : spec.title === undefined
            ? spec.message
            : `${spec.title}\n\n${spec.message}`;
      const strategy =
        spec.method === 'merge' ? 'noFastForward' : spec.method === 'squash' ? 'squash' : 'rebase';
      const completion = {
        mergeStrategy: strategy,
        deleteSourceBranch: spec.deleteBranch === true,
        ...(message === undefined && spec.title === undefined
          ? {}
          : { mergeCommitMessage: message ?? title }),
      };
      const patched = await api.object(
        {
          method: 'PATCH',
          url: prUrl(loc.value, n.value),
          json: {
            status: 'completed',
            lastMergeSourceCommit: { commitId: head },
            completionOptions: completion,
          },
          onError: (f) => {
            if (f.status === 400 || f.status === 409) {
              const moved = /lastMergeSourceCommit|source branch.*(changed|updated)|TF401181/i.test(
                f.message,
              );
              return moved
                ? precondition(
                    'headChanged',
                    'The pull request head moved since it was reviewed.',
                    { status: f.status },
                  )
                : precondition(
                    'notMergeable',
                    `The pull request cannot be completed: ${f.message}`,
                    { status: f.status },
                  );
            }
            return undefined;
          },
        },
        c,
      );
      if (!patched.ok) return patched;
      // Completion is asynchronous on the server; poll briefly for the outcome.
      let state = patched.value;
      for (let attempt = 0; ; attempt++) {
        const s = str(state, 'status');
        const ms = str(state, 'mergeStatus');
        if (s === 'completed') {
          return ok({ merged: true, sha: str(obj(state, 'lastMergeCommit'), 'commitId') ?? null });
        }
        if (s === 'abandoned')
          return err(precondition('notOpen', 'The pull request was abandoned.'));
        if (ms === 'conflicts' || ms === 'failure' || ms === 'rejectedByPolicy') {
          return err(
            precondition('notMergeable', 'The pull request cannot be merged.', {
              mergeStatus: ms,
              ...(str(state, 'mergeFailureMessage') === undefined
                ? {}
                : { detail: str(state, 'mergeFailureMessage') }),
            }),
          );
        }
        if (attempt >= 6) return ok({ merged: false, sha: null });
        await api.transport.sleep(Math.min(4000, 500 * 2 ** attempt), c.signal);
        if (c.signal?.aborted === true) return err(abortReason(c.signal));
        const again = await fetchRaw(loc.value, n.value, c);
        if (!again.ok) return again;
        state = again.value;
      }
    });

  const review = (
    repo: HostedRepoId,
    number: number,
    spec: HostedReviewSpec,
    o?: CallOptions,
  ): AsyncResult<HostedReview> =>
    api.scope<HostedReview>(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      const n = validNumber(number);
      if (!n.ok) return n;
      if (spec.event === 'comment' && spec.body.trim() === '' && spec.comments.length === 0) {
        return err(
          invalid('hosting.azure.emptyReview', 'A comment review needs a body or line comments.'),
        );
      }
      for (const cm of spec.comments) {
        if (!Number.isInteger(cm.line) || cm.line < 1 || cm.path.trim() === '') {
          return err(
            invalid(
              'hosting.azure.comment',
              'A line comment needs a path and a line of 1 or more.',
              { path: cm.path, line: cm.line },
            ),
          );
        }
      }
      const me = await api.connection(loc.value.collectionUrl, c);
      if (!me.ok) return me;
      const threadsUrl = `${prUrl(loc.value, n.value)}/threads`;
      const created: { thread: number; comment: number }[] = [];
      const rollback = async (): Promise<void> => {
        for (const t of created.splice(0).reverse()) {
          // Best effort and uncancellable on purpose: a cancelled review must not leave comments.
          await api.send({
            method: 'DELETE',
            url: `${threadsUrl}/${t.thread}/comments/${t.comment}`,
          });
        }
      };
      const post = async (json: unknown): AsyncResult<number> => {
        const r = await api.object({ method: 'POST', url: threadsUrl, json, idempotent: false }, c);
        if (!r.ok) return r;
        const tid = num(r.value, 'id');
        const cid = num(objects(r.value, 'comments')[0], 'id') ?? 1;
        if (tid === undefined) return err(badResponse('thread'));
        created.push({ thread: tid, comment: cid });
        return ok(tid);
      };
      for (const cm of spec.comments) {
        const path = cm.path.startsWith('/') ? cm.path : `/${cm.path.replace(/\\/g, '/')}`;
        const side = cm.side === 'left' ? 'left' : 'right';
        const pos = { line: cm.line, offset: 1 };
        const content =
          cm.suggestion === undefined
            ? cm.body
            : `${cm.body}\n\nSuggested change:\n\`\`\`\n${cm.suggestion}\n\`\`\``;
        const t = await post({
          comments: [{ parentCommentId: 0, content, commentType: 1 }],
          status: 'active',
          threadContext: { filePath: path, [`${side}FileStart`]: pos, [`${side}FileEnd`]: pos },
        });
        if (!t.ok) {
          await rollback();
          return t;
        }
      }
      if (spec.body.trim() !== '') {
        const t = await post({
          comments: [{ parentCommentId: 0, content: spec.body, commentType: 1 }],
          status: 'active',
        });
        if (!t.ok) {
          await rollback();
          return t;
        }
      }
      const web = `${repoWebUrl(loc.value)}/pullrequest/${n.value}`;
      if (spec.event === 'comment') {
        const first = created[0];
        return ok({
          id: `thread:${first?.thread ?? 0}`,
          state: 'comment',
          webUrl: first === undefined ? web : `${web}?discussionId=${first.thread}`,
        });
      }
      const vote = await api.object(
        {
          method: 'PUT',
          url: `${prUrl(loc.value, n.value)}/reviewers/${encodeURIComponent(me.value.userId)}`,
          json: { vote: spec.event === 'approve' ? votes.approve : votes.requestChanges },
        },
        c,
      );
      if (!vote.ok) {
        await rollback();
        return vote;
      }
      return ok({ id: `vote:${n.value}:${me.value.userId}`, state: spec.event, webUrl: web });
    });

  const diff = (repo: HostedRepoId, number: number, o?: CallOptions): AsyncResult<string> =>
    api.scope(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      const n = validNumber(number);
      if (!n.ok) return n;
      const base = prUrl(loc.value, n.value);
      const its = await api.object({ method: 'GET', url: `${base}/iterations` }, c);
      if (!its.ok) return its;
      let last: JsonObject | undefined;
      for (const it of valueObjects(its.value)) {
        if ((num(it, 'id') ?? 0) >= (num(last, 'id') ?? 0)) last = it;
      }
      const iteration = num(last, 'id');
      const baseSha = str(obj(last, 'commonRefCommit'), 'commitId');
      const headSha = str(obj(last, 'sourceRefCommit'), 'commitId');
      if (
        last === undefined ||
        iteration === undefined ||
        baseSha === undefined ||
        headSha === undefined
      ) {
        return err(notFound('the pull request iterations'));
      }
      const entries: { path: string; oldPath?: string; kind: FileChangeKind }[] = [];
      for (let skip = 0; ;) {
        const page = await api.object(
          {
            method: 'GET',
            url: `${base}/iterations/${iteration}/changes`,
            query: { $top: 2000, $skip: skip },
          },
          c,
        );
        if (!page.ok) return page;
        for (const e of objects(page.value, 'changeEntries')) {
          const item = obj(e, 'item');
          const path = str(item, 'path');
          if (
            path === undefined ||
            item?.['isFolder'] === true ||
            str(item, 'gitObjectType') === 'tree'
          )
            continue;
          const type = (str(e, 'changeType') ?? 'edit').toLowerCase();
          const kind: FileChangeKind = type.includes('rename')
            ? 'rename'
            : type.includes('delete')
              ? 'delete'
              : type.includes('add')
                ? 'add'
                : 'edit';
          const originalPath = str(e, 'originalPath');
          entries.push({
            path: path.replace(/^\//, ''),
            kind,
            ...(originalPath === undefined ? {} : { oldPath: originalPath.replace(/^\//, '') }),
          });
          if (entries.length > maxDiffFiles) {
            return err(
              precondition('tooLarge', 'The pull request changes too many files to diff.', {
                files: entries.length,
                limit: maxDiffFiles,
              }),
            );
          }
        }
        const nextSkip = num(page.value, 'nextSkip');
        if (
          nextSkip === undefined ||
          nextSkip <= skip ||
          asArray(page.value['changeEntries']).length === 0
        )
          break;
        skip = nextSkip;
      }
      const content = async (path: string, sha: string): AsyncResult<Uint8Array | 'oversize'> => {
        const r = await api.send(
          {
            method: 'GET',
            url: `${repoApiUrl(loc.value)}/items`,
            query: {
              path: `/${path}`,
              'versionDescriptor.version': sha,
              'versionDescriptor.versionType': 'commit',
              $format: 'octetstream',
              download: true,
            },
            accept: 'application/octet-stream',
            maxResponseBytes: maxDiffFileBytes,
          },
          c,
        );
        if (r.ok) return ok(r.value.body);
        if (r.error.code === 'Io' && r.error.details['maxResponseBytes'] !== undefined)
          return ok('oversize');
        return r;
      };
      // Each file is formatted as soon as its contents arrive, so raw contents never pile up;
      // the total budget is enforced as the texts are produced.
      let total = 0;
      const tooLarge = (): Result<never> =>
        err(
          precondition('tooLarge', 'The pull request diff is too large.', {
            limit: maxDiffBytes,
          }),
        );
      const loaded = await mapPool(
        entries,
        diffConcurrency,
        c.signal,
        async (e): AsyncResult<string> => {
          const wantOld = e.kind !== 'add';
          const wantNew = e.kind !== 'delete';
          const oldC = wantOld ? await content(e.oldPath ?? e.path, baseSha) : ok(undefined);
          if (!oldC.ok) return oldC;
          if (total > maxDiffBytes) return tooLarge();
          const newC = wantNew ? await content(e.path, headSha) : ok(undefined);
          if (!newC.ok) return newC;
          if (total > maxDiffBytes) return tooLarge();
          // Oversized files become distinct opaque blobs so they are reported as binary, not diffed.
          const side = (
            v: Uint8Array | 'oversize' | undefined,
            marker: number,
          ): Uint8Array | undefined => (v === 'oversize' ? new Uint8Array([0, marker]) : v);
          const oldB = side(oldC.value, 1);
          const newB = side(newC.value, 2);
          const change: FileChange = {
            kind: e.kind,
            path: e.path,
            ...(e.oldPath === undefined ? {} : { oldPath: e.oldPath }),
            ...(oldB === undefined ? {} : { oldContent: oldB }),
            ...(newB === undefined ? {} : { newContent: newB }),
          };
          const text = formatFileDiff(change);
          total += text.length;
          return total > maxDiffBytes ? tooLarge() : ok(text);
        },
      );
      if (!loaded.ok) return loaded;
      return ok(loaded.value.join(''));
    });

  return { list, get, create, merge, review, diff };
}
