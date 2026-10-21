import { describe, expect, it } from 'vitest';

import { code, value } from './__fixtures__/harness.js';
import { obj, payload } from './__fixtures__/load.js';
import {
  asArray,
  asObject,
  ciStateOf,
  combineCi,
  forkSourceId,
  mapCheck,
  mapCiStatus,
  mapIssue,
  mapList,
  mapMergeRequest,
  mapRepo,
  mapTemplate,
  mapUser,
  mapped,
  mergeableOf,
  renderChange,
  reviewStateOf,
  seconds,
} from './mappers.js';

const base = { host: 'gitlab.com', owner: 'acme/platform', name: 'app' };
const baseClone = 'https://gitlab.com/acme/platform/app.git';
const ctx = { base, baseCloneUrl: baseClone };

describe('mapUser', () => {
  it('maps login, name and avatar; drops null avatars', () => {
    expect(mapUser(payload('user'))).toEqual({
      login: 'ann',
      name: 'Ann Álvarez',
      avatarUrl: 'https://gitlab.com/uploads/-/system/user/avatar/1/avatar.png',
    });
    expect(mapUser({ username: 'x', name: '', avatar_url: null })).toEqual({ login: 'x' });
  });
  it('fails without a username', () => {
    expect(code(mapped('user', () => mapUser({})))).toBe('ParseError');
    expect(code(mapped('user', () => mapUser('x')))).toBe('ParseError');
  });
});

describe('mapRepo', () => {
  it('maps a project of a nested group', async () => {
    await expect(
      JSON.stringify(mapRepo(payload('project'), 'gitlab.com'), null, 2) + '\n',
    ).toMatchFileSnapshot('./__golden__/project.json');
    const r = mapRepo(payload('project'), 'gitlab.com');
    expect(r.id).toEqual(base);
    expect(r.private).toBe(true);
    expect(r.updatedAt).toBe(Math.floor(Date.parse('2024-03-05T12:30:45.123Z') / 1000));
  });

  it('maps a public fork with a parent, null branch and no ssh url', async () => {
    await expect(
      JSON.stringify(mapRepo(payload('project-fork'), 'gitlab.com'), null, 2) + '\n',
    ).toMatchFileSnapshot('./__golden__/project-fork.json');
    const r = mapRepo(payload('project-fork'), 'gitlab.com');
    expect(r.fork).toBe(true);
    expect(r.parent).toEqual(base);
    expect(r.defaultBranch).toBeNull();
    expect(r.sshCloneUrl).toBeNull();
    expect(r.private).toBe(false);
  });

  it('internal visibility is private; missing dates are 0', () => {
    const o = {
      ...obj('project'),
      visibility: 'internal',
      last_activity_at: undefined,
      created_at: 'x',
    };
    const r = mapRepo(o, 'h');
    expect(r.private).toBe(true);
    expect(r.updatedAt).toBe(0);
  });

  it('rejects payloads without a namespace or required fields', () => {
    expect(
      code(mapped('p', () => mapRepo({ ...obj('project'), path_with_namespace: 'solo' }, 'h'))),
    ).toBe('ParseError');
    expect(code(mapped('p', () => mapRepo({}, 'h')))).toBe('ParseError');
    expect(code(mapped('p', () => mapRepo({ ...obj('project'), web_url: 1 }, 'h')))).toBe(
      'ParseError',
    );
  });
});

describe('mapMergeRequest', () => {
  it('maps an open merge request (golden)', async () => {
    const pr = mapMergeRequest(payload('mr-open'), ctx);
    await expect(JSON.stringify(pr, null, 2) + '\n').toMatchFileSnapshot(
      './__golden__/mr-open.json',
    );
    expect(pr.head.repo).toEqual(base);
    expect(pr.checkoutRef).toBe('refs/merge-requests/7/head');
    expect(pr.body).toContain('\r\n');
    expect(pr.labels).toEqual(['backend', 'needs-review']);
    expect(pr.base.sha).toBe('2'.repeat(40));
  });

  it('maps a draft from a fork: prefix stripped, source resolved or null', async () => {
    const source = {
      repo: { host: 'gitlab.com', owner: 'bob', name: 'app' },
      cloneUrl: 'https://gitlab.com/bob/app.git',
    };
    const pr = mapMergeRequest(payload('mr-fork-draft'), { ...ctx, source });
    await expect(JSON.stringify(pr, null, 2) + '\n').toMatchFileSnapshot(
      './__golden__/mr-fork-draft.json',
    );
    expect(pr.title).toBe('Fix typo');
    expect(pr.draft).toBe(true);
    expect(pr.head.repo?.owner).toBe('bob');
    expect(pr.mergeable).toBeNull();
    const deleted = mapMergeRequest(payload('mr-fork-draft'), ctx);
    expect(deleted.head.repo).toBeNull();
    expect(deleted.head.cloneUrl).toBeNull();
    expect(deleted.base.sha).toBe('');
  });

  it('maps a merged merge request with object labels and a ghost author', async () => {
    const pr = mapMergeRequest(payload('mr-merged'), ctx);
    await expect(JSON.stringify(pr, null, 2) + '\n').toMatchFileSnapshot(
      './__golden__/mr-merged.json',
    );
    expect(pr.state).toBe('merged');
    expect(pr.labels).toEqual(['done']);
    expect(pr.author.login).toBe('ghost');
    expect(pr.mergeable).toBeNull();
    expect(pr.mergedAt).toBe(Date.parse('2024-01-02T00:00:00Z') / 1000);
  });

  it('maps states: locked is open, closed stays closed, unknown is open', () => {
    const st = (state: string) => mapMergeRequest({ ...obj('mr-open'), state }, ctx).state;
    expect(st('locked')).toBe('open');
    expect(st('closed')).toBe('closed');
    expect(st('weird')).toBe('open');
    // Prototype names are unknown states, not functions picked up from Object.prototype.
    expect(st('toString')).toBe('open');
    expect(st('__proto__')).toBe('open');
  });

  it('keeps the title of a non-draft that merely starts with "Draft"', () => {
    expect(mapMergeRequest({ ...obj('mr-open'), title: 'Draft design notes' }, ctx).title).toBe(
      'Draft design notes',
    );
    expect(
      mapMergeRequest({ ...obj('mr-open'), title: '[WIP] x', work_in_progress: true }, ctx).title,
    ).toBe('x');
  });

  it('falls back to diff_refs for the head sha and to empty strings', () => {
    const o = { ...obj('mr-open'), sha: undefined };
    expect(mapMergeRequest(o, ctx).head.sha).toBe('b3f0c2a9d4e5f60718293a4b5c6d7e8f90a1b2c3');
    expect(mapMergeRequest({ ...o, diff_refs: undefined }, ctx).head.sha).toBe('');
  });

  it('rejects a payload without iid', () => {
    expect(code(mapped('mr', () => mapMergeRequest({ ...obj('mr-open'), iid: 'x' }, ctx)))).toBe(
      'ParseError',
    );
  });

  it('forkSourceId only differs for forks', () => {
    expect(forkSourceId(payload('mr-open'))).toBeUndefined();
    expect(forkSourceId(payload('mr-fork-draft'))).toBe(77);
    expect(forkSourceId(null)).toBeUndefined();
  });
});

describe('review and merge status', () => {
  it('derives the review state', () => {
    expect(reviewStateOf({ detailed_merge_status: 'requested_changes' }, undefined)).toBe(
      'changesRequested',
    );
    expect(reviewStateOf({}, { approved_by: [{}], approvals_left: 0 })).toBe('approved');
    expect(reviewStateOf({}, { approved_by: [{}] })).toBe('approved');
    expect(reviewStateOf({}, { approved_by: [{}], approvals_left: 1 })).toBe('reviewRequired');
    expect(reviewStateOf({ detailed_merge_status: 'not_approved' }, { approved_by: [] })).toBe(
      'reviewRequired',
    );
    expect(reviewStateOf({ detailed_merge_status: 'mergeable' }, undefined)).toBe('none');
  });

  it('derives mergeability', () => {
    expect(mergeableOf({ detailed_merge_status: 'mergeable' })).toBe(true);
    expect(mergeableOf({ detailed_merge_status: 'checking' })).toBeNull();
    expect(mergeableOf({ detailed_merge_status: 'conflict' })).toBe(false);
    expect(mergeableOf({ detailed_merge_status: 'ci_must_pass' })).toBe(false);
    expect(mergeableOf({ has_conflicts: true })).toBe(false);
    expect(mergeableOf({ merge_status: 'can_be_merged' })).toBe(true);
    expect(mergeableOf({ merge_status: 'cannot_be_merged' })).toBe(false);
    expect(mergeableOf({ merge_status: 'checking' })).toBeNull();
    expect(mergeableOf({})).toBeNull();
  });
});

describe('mapIssue', () => {
  it('maps an issue (golden)', async () => {
    const issue = mapIssue(payload('issue'));
    await expect(JSON.stringify(issue, null, 2) + '\n').toMatchFileSnapshot(
      './__golden__/issue.json',
    );
    expect(issue.key).toBe('#3');
    expect(mapIssue({ ...obj('issue'), state: 'closed' }).state).toBe('closed');
  });
  it('fails without title', () => {
    expect(code(mapped('issue', () => mapIssue({ iid: 1, web_url: 'x' })))).toBe('ParseError');
  });
});

describe('CI mapping', () => {
  it('maps job statuses', () => {
    expect(ciStateOf('success')).toBe('success');
    expect(ciStateOf('failed')).toBe('failure');
    expect(ciStateOf('canceled')).toBe('error');
    for (const s of [
      'created',
      'pending',
      'running',
      'preparing',
      'scheduled',
      'waiting_for_resource',
    ]) {
      expect(ciStateOf(s)).toBe('pending');
    }
    for (const s of ['skipped', 'manual', 'brand-new']) expect(ciStateOf(s)).toBe('none');
  });

  it('combines states with failure first', () => {
    expect(combineCi(['success', 'pending', 'failure'])).toBe('failure');
    expect(combineCi(['success', 'error'])).toBe('error');
    expect(combineCi(['success', 'pending', 'none'])).toBe('pending');
    expect(combineCi(['none', 'success'])).toBe('success');
    expect(combineCi([])).toBe('none');
  });

  it('allowed failures are warnings that do not fail the commit', () => {
    const list = payload('statuses') as unknown[];
    const lint = mapCheck(list[2]);
    expect(lint.allowedFailure).toBe(true);
    expect(lint.check.state).toBe('error');
    const ci = mapCiStatus('a'.repeat(40), list, {
      web_url: 'https://gitlab.com/p/-/pipelines/9',
      status: 'running',
    });
    expect(ci.state).toBe('pending');
    expect(ci.url).toBe('https://gitlab.com/p/-/pipelines/9');
    expect(ci.checks.map((c) => c.name)).toEqual(['build', 'test', 'lint', 'deploy']);
    expect(ci.checks[1]?.description).toBe('3 of 9');
    expect(ci.checks[2]?.url).toBeNull();
  });

  it('without statuses the pipeline decides; without both it is none', () => {
    expect(mapCiStatus('s', [], { status: 'failed', web_url: 'u' }).state).toBe('failure');
    expect(mapCiStatus('s', [], undefined)).toEqual({
      sha: 's',
      state: 'none',
      checks: [],
      url: null,
    });
    expect(mapCiStatus('s', [], { status: 'success' }).url).toBeNull();
  });

  it('names a status after its ref when it has no name', () => {
    expect(mapCheck({ status: 'success', ref: 'main' }).check.name).toBe('main');
    expect(mapCheck({ status: 'success' }).check.name).toBe('status');
  });
});

describe('templates, lists and helpers', () => {
  it('names the Default template "default"', () => {
    expect(mapTemplate('Default', { content: 'x' })).toEqual({ name: 'default', body: 'x' });
    expect(mapTemplate('Bug', { content: 'y' }).name).toBe('Bug');
  });

  it('mapList reports a non-list and bad elements', () => {
    expect(code(mapList({}, 'things', (e) => e))).toBe('ParseError');
    expect(code(mapList([{}], 'things', mapUser))).toBe('ParseError');
    expect(value(mapList([], 'things', mapUser))).toEqual([]);
  });

  it('seconds and the object readers are defensive', () => {
    expect(seconds('2024-01-01T00:00:00Z', null)).toBe(1_704_067_200);
    expect(seconds('nope', 5)).toBe(5);
    expect(seconds(undefined, null)).toBeNull();
    expect(asObject([])).toBeUndefined();
    expect(asObject(null)).toBeUndefined();
    expect(asArray({})).toBeUndefined();
  });

  it('mapped rethrows unexpected errors', () => {
    expect(() =>
      mapped('x', () => {
        throw new TypeError('bug');
      }),
    ).toThrow('bug');
  });
});

describe('renderChange', () => {
  it('renders modified, new, deleted and renamed files as git diffs (golden)', async () => {
    const changes = (obj('changes')['changes'] as unknown[]).map(renderChange).join('');
    await expect(changes).toMatchFileSnapshot('./__golden__/changes.diff');
    expect(changes).toContain(
      'diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@',
    );
    expect(changes).toContain('new file mode 100644\n--- /dev/null\n+++ b/docs/n.md');
    expect(changes).toContain('deleted file mode 100644\n--- a/gone.txt\n+++ /dev/null');
    expect(changes).toContain(
      'old mode 100644\nnew mode 100755\nrename from x.sh\nrename to bin/x.sh\n',
    );
  });
  it('adds the missing final newline and rejects non-objects', () => {
    expect(renderChange({ old_path: 'a', new_path: 'a', diff: '@@ x' }).endsWith('@@ x\n')).toBe(
      true,
    );
    expect(code(mapped('c', () => renderChange(1)))).toBe('ParseError');
  });
});
