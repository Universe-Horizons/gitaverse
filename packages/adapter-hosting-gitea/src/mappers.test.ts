import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { code, fail, val } from './__fixtures__/helpers.js';
import {
  addWip,
  aggregateReviews,
  hasWipPrefix,
  mapCiState,
  mapCiStatus,
  mapCurrentUser,
  mapIssue,
  mapPull,
  mapRepo,
  mapReview,
  mapSshKey,
  mapTemplate,
  mapUser,
  stripWip,
  toSeconds,
  toSecondsOrNull,
  worstState,
  type MapContext,
} from './mappers.js';

const golden = (name: string): unknown =>
  JSON.parse(
    readFileSync(fileURLToPath(new URL(`./__golden__/${name}`, import.meta.url)), 'utf8'),
  ) as unknown;

const ctx: MapContext = {
  host: 'git.example.test',
  web: 'https://git.example.test',
  what: 'testing',
};

describe('toSeconds / toSecondsOrNull', () => {
  it('parses ISO dates with offsets and rounds down', () => {
    expect(toSeconds('2024-03-01T10:00:00Z')).toBe(1709287200);
    expect(toSeconds('2024-03-01T12:00:00+02:00')).toBe(1709287200);
    expect(toSeconds('2024-03-01T10:00:00.999Z')).toBe(1709287200);
  });

  it('is 0 for missing or invalid input and null for Go zero time', () => {
    expect(toSeconds(undefined)).toBe(0);
    expect(toSeconds('yesterday')).toBe(0);
    expect(toSeconds('0001-01-01T00:00:00Z')).toBe(0);
    expect(toSeconds('1969-12-31T23:59:59Z')).toBe(0);
    expect(toSecondsOrNull('0001-01-01T00:00:00Z')).toBeNull();
    expect(toSecondsOrNull(null)).toBeNull();
    expect(toSecondsOrNull(5)).toBeNull();
    expect(toSecondsOrNull('nope')).toBeNull();
    expect(toSecondsOrNull('2024-03-01T10:00:00Z')).toBe(1709287200);
  });
});

describe('mapUser', () => {
  it('maps login, name, avatar; empty strings are dropped', () => {
    expect(mapUser({ login: 'a', full_name: 'A B', avatar_url: 'https://x/a' })).toEqual({
      login: 'a',
      name: 'A B',
      avatarUrl: 'https://x/a',
    });
    expect(mapUser({ login: 'a', full_name: '', avatar_url: '' })).toEqual({ login: 'a' });
    expect(mapUser({ username: 'forgejo-style' })).toEqual({ login: 'forgejo-style' });
  });

  it('is undefined for anything that is not a user', () => {
    for (const x of [null, undefined, 3, 'a', [], {}, { login: '' }, { login: 5 }])
      expect(mapUser(x)).toBeUndefined();
  });

  it('mapCurrentUser fails with ParseError for a payload without login', () => {
    expect(code(mapCurrentUser({}, ctx))).toBe('ParseError');
    expect(val(mapCurrentUser({ login: 'z' }, ctx)).login).toBe('z');
  });
});

describe('mapRepo (golden repo.json)', () => {
  it('maps a private fork with a parent, unicode name and offset timestamps', () => {
    expect(val(mapRepo(golden('repo.json'), ctx))).toEqual({
      id: { host: 'git.example.test', owner: 'mira', name: 'Ünïcode-Repo' },
      description: 'A repo with "quotes"\nand a newline 日本語',
      private: true,
      fork: true,
      parent: { host: 'git.example.test', owner: 'upstream', name: 'base' },
      defaultBranch: 'trunk',
      webUrl: 'https://git.example.test/mira/%C3%9Cn%C3%AFcode-Repo',
      httpsCloneUrl: 'https://git.example.test/mira/%C3%9Cn%C3%AFcode-Repo.git',
      sshCloneUrl: 'git@git.example.test:mira/Ünïcode-Repo.git',
      updatedAt: 1709548245,
    });
  });

  it('falls back to URLs built from the web root and to full_name for the owner', () => {
    const r = val(mapRepo({ name: 'x', full_name: 'o/x', default_branch: '', ssh_url: '' }, ctx));
    expect(r.id.owner).toBe('o');
    expect(r.webUrl).toBe('https://git.example.test/o/x');
    expect(r.httpsCloneUrl).toBe('https://git.example.test/o/x.git');
    expect(r.sshCloneUrl).toBeNull();
    expect(r.defaultBranch).toBeNull();
    expect(r.parent).toBeNull();
    expect(r.updatedAt).toBe(0);
  });

  it('rejects payloads without an owner or a name', () => {
    for (const x of [
      null,
      1,
      [],
      {},
      { name: 'x' },
      { owner: { login: 'o' } },
      { owner: { login: '' }, name: 'x' },
    ])
      expect(code(mapRepo(x, ctx))).toBe('ParseError');
  });
});

describe('mapPull (golden)', () => {
  it('maps an open draft from a fork with reviewers, labels and CRLF body', () => {
    const pr = val(mapPull(golden('pull-open.json'), ctx));
    expect(pr).toMatchObject({
      number: 7,
      title: 'Faster parser — überschnell',
      body: 'Line one\r\nLine two\r\n\r\n- [ ] tests',
      state: 'open',
      draft: true,
      webUrl: 'https://git.example.test/mira/app/pulls/7',
      checkoutRef: 'refs/pull/7/head',
      labels: ['bug', 'parser/perf'],
      reviewState: 'reviewRequired',
      mergeable: true,
      createdAt: 1709287200,
      updatedAt: 1709370000,
      mergedAt: null,
    });
    expect(pr.author).toEqual({
      login: 'mira',
      name: 'Mira Lindqvist',
      avatarUrl: 'https://git.example.test/avatars/7a1f',
    });
    expect(pr.assignees.map((a) => a.login)).toEqual(['noor']);
    expect(pr.reviewers.map((a) => a.login)).toEqual(['ola', 'noor']);
    expect(pr.head).toEqual({
      ref: 'parser-perf',
      sha: '2'.repeat(40),
      repo: { host: 'git.example.test', owner: 'noor', name: 'app' },
      cloneUrl: 'https://git.example.test/noor/app.git',
    });
    expect(pr.base.repo).toEqual({ host: 'git.example.test', owner: 'mira', name: 'app' });
  });

  it('maps a merged pull request whose fork was deleted (null lists, null body)', () => {
    const pr = val(mapPull(golden('pull-merged-forkdeleted.json'), ctx));
    expect(pr).toMatchObject({
      state: 'merged',
      body: '',
      labels: [],
      assignees: [],
      reviewers: [],
      reviewState: 'none',
      mergeable: null,
      mergedAt: 1712297228,
      draft: false,
    });
    expect(pr.head.repo).toBeNull();
    expect(pr.head.cloneUrl).toBeNull();
    expect(pr.head.sha).toBe('4'.repeat(40));
  });

  it('a closed, unmerged pull request has no merge time even with Go zero time', () => {
    const pr = val(mapPull(golden('pull-closed-zero-merged.json'), ctx));
    expect(pr.state).toBe('closed');
    expect(pr.mergedAt).toBeNull();
    expect(pr.webUrl).toBe('https://git.example.test/mira/app/pulls/4');
    expect(pr.base.sha).toBe('');
  });

  it('uses an explicit review state when given', () => {
    expect(val(mapPull(golden('pull-open.json'), ctx, 'approved')).reviewState).toBe('approved');
  });

  it('rejects a missing number, number 0, non-integers, missing author', () => {
    const ok = golden('pull-open.json') as Record<string, unknown>;
    for (const patch of [
      { number: undefined },
      { number: 0 },
      { number: 1.5 },
      { number: '7' },
      { user: null },
    ])
      expect(code(mapPull({ ...ok, ...patch }, ctx))).toBe('ParseError');
    expect(code(mapPull(null, ctx))).toBe('ParseError');
    expect(code(mapPull([], ctx))).toBe('ParseError');
  });

  it('the draft flag and the WIP prefix are independent signals', () => {
    const base = golden('pull-merged-forkdeleted.json') as Record<string, unknown>;
    expect(val(mapPull({ ...base, title: 'x', draft: true }, ctx)).draft).toBe(true);
    expect(val(mapPull({ ...base, title: 'WIP:x' }, ctx))).toMatchObject({
      draft: true,
      title: 'x',
    });
  });

  it('prefers the single assignee when the list is missing', () => {
    const base = golden('pull-merged-forkdeleted.json') as Record<string, unknown>;
    const pr = val(mapPull({ ...base, assignee: { login: 'solo' }, assignees: null }, ctx));
    expect(pr.assignees.map((a) => a.login)).toEqual(['solo']);
  });
});

describe('WIP helpers', () => {
  it('recognise Gitea default prefixes case-insensitively', () => {
    expect(hasWipPrefix('WIP: x')).toBe(true);
    expect(hasWipPrefix('wip:x')).toBe(true);
    expect(hasWipPrefix('  [WIP] x')).toBe(true);
    expect(hasWipPrefix('WIPE out')).toBe(false);
    expect(hasWipPrefix('x WIP: y')).toBe(false);
    expect(stripWip('[wip]   title')).toBe('title');
    expect(stripWip('plain')).toBe('plain');
    expect(addWip('t')).toBe('WIP: t');
    expect(addWip('[WIP] t')).toBe('[WIP] t');
  });
});

describe('aggregateReviews', () => {
  const r = (id: number, state: string, login: string, dismissed = false) => ({
    id,
    state,
    dismissed,
    user: { login },
  });

  it('ignores comments, pending and dismissed reviews; later review of a user wins', () => {
    expect(aggregateReviews([], 0)).toBe('none');
    expect(aggregateReviews([], 2)).toBe('reviewRequired');
    expect(aggregateReviews([r(1, 'COMMENT', 'a'), r(2, 'PENDING', 'b')], 0)).toBe('none');
    expect(aggregateReviews([r(1, 'APPROVED', 'a', true)], 0)).toBe('none');
    expect(aggregateReviews([r(1, 'REQUEST_CHANGES', 'a'), r(2, 'APPROVED', 'a')], 0)).toBe(
      'approved',
    );
    expect(aggregateReviews([r(2, 'APPROVED', 'a'), r(1, 'REQUEST_CHANGES', 'a')], 0)).toBe(
      'approved',
    );
    expect(aggregateReviews([r(1, 'APPROVED', 'a'), r(2, 'REQUEST_CHANGES', 'b')], 0)).toBe(
      'changesRequested',
    );
    expect(aggregateReviews([r(1, 'APPROVED', 'A'), r(2, 'REQUEST_CHANGES', 'a')], 0)).toBe(
      'changesRequested',
    );
  });

  it('tolerates junk entries', () => {
    expect(
      aggregateReviews(
        [null, 3, 'x', {}, { state: 'APPROVED' }, { state: 'APPROVED', user: {} }],
        0,
      ),
    ).toBe('none');
  });
});

describe('mapIssue (golden)', () => {
  it('maps a closed issue', () => {
    const i = val(mapIssue(golden('issue.json'), ctx));
    expect(i).toEqual({
      number: 12,
      key: '#12',
      title: 'Crash 💥 on "start"',
      body: 'Steps:\r\n1. run\r\n2. crash',
      state: 'closed',
      author: { login: 'noor', name: 'Noor' },
      webUrl: 'https://git.example.test/mira/app/issues/12',
      labels: ['bug'],
      assignees: [{ login: 'mira' }],
      createdAt: 1704877200,
      updatedAt: 1704963600,
    });
  });

  it('is Ok(undefined) for a pull request and ParseError for broken payloads', () => {
    expect(
      val(mapIssue({ ...(golden('issue.json') as object), pull_request: { merged: false } }, ctx)),
    ).toBeUndefined();
    expect(code(mapIssue({ number: 1 }, ctx))).toBe('ParseError');
    expect(code(mapIssue({ user: { login: 'a' } }, ctx))).toBe('ParseError');
    expect(code(mapIssue(null, ctx))).toBe('ParseError');
  });

  it('builds a web URL from the repository when html_url is missing', () => {
    const i = val(
      mapIssue({ number: 3, user: { login: 'a' }, repository: { full_name: 'o/r' } }, ctx),
    );
    expect(i?.webUrl).toBe('https://git.example.test/o/r/issues/3');
    expect(i?.state).toBe('open');
  });
});

describe('CI mapping (golden)', () => {
  it('maps the combined status with unknown states as none', () => {
    const s = val(
      mapCiStatus(golden('combined-status.json'), ctx, 'https://git.example.test/mira/app'),
    );
    expect(s.state).toBe('failure');
    expect(s.sha).toBe('2'.repeat(40));
    expect(s.url).toBe(`https://git.example.test/mira/app/commit/${'2'.repeat(40)}`);
    expect(s.checks).toEqual([
      {
        name: 'ci/build',
        state: 'success',
        url: 'https://ci.example.test/job/1',
        description: 'Build passed',
      },
      { name: 'ci/lint', state: 'failure', url: null },
      { name: 'ci/coverage', state: 'pending', url: null },
      { name: 'ci/future', state: 'none', url: null },
    ]);
  });

  it('derives the state from checks when the server gives none, and none for no checks', () => {
    const noState = {
      sha: 'a'.repeat(40),
      statuses: [
        { context: 'a', status: 'success' },
        { context: 'b', status: 'error' },
      ],
    };
    expect(val(mapCiStatus(noState, ctx, 'w')).state).toBe('error');
    expect(
      val(mapCiStatus({ state: 'pending', sha: 'a'.repeat(40), statuses: [] }, ctx, 'w')).state,
    ).toBe('none');
    expect(val(mapCiStatus({ state: '', sha: 'abc', statuses: null }, ctx, 'w'))).toMatchObject({
      state: 'none',
      url: null,
    });
    expect(code(mapCiStatus(null, ctx, 'w'))).toBe('ParseError');
  });

  it('mapCiState and worstState', () => {
    expect(mapCiState('SUCCESS')).toBe('success');
    expect(mapCiState('error')).toBe('error');
    expect(mapCiState('warning')).toBe('pending');
    expect(mapCiState(undefined)).toBe('none');
    expect(mapCiState(5)).toBe('none');
    expect(worstState([])).toBe('none');
    expect(
      worstState([
        { name: 'a', state: 'success', url: null },
        { name: 'b', state: 'pending', url: null },
      ]),
    ).toBe('pending');
  });
});

describe('review, key and template mappers', () => {
  it('mapReview', () => {
    expect(val(mapReview({ id: 5, html_url: 'https://x/r' }, ctx, 'approve'))).toEqual({
      id: '5',
      state: 'approve',
      webUrl: 'https://x/r',
    });
    expect(val(mapReview({ id: 5, html_url: '' }, ctx, 'comment')).webUrl).toBeNull();
    expect(code(mapReview({}, ctx, 'comment'))).toBe('ParseError');
    expect(code(mapReview(7, ctx, 'comment'))).toBe('ParseError');
  });

  it('mapSshKey and mapTemplate', () => {
    expect(val(mapSshKey({ id: 3, title: 'T' }, ctx))).toEqual({ id: '3', title: 'T' });
    expect(val(mapSshKey({ id: 3 }, ctx)).title).toBe('');
    expect(code(mapSshKey({ title: 'x' }, ctx))).toBe('ParseError');
    expect(code(mapSshKey(null, ctx))).toBe('ParseError');
    expect(mapTemplate('default', 'b')).toEqual({ name: 'default', body: 'b' });
    expect(fail(mapSshKey(1, ctx)).code).toBe('ParseError');
  });
});
