import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { expectGolden, recorded } from './__fixtures__/recorded.js';
import { asObject } from './json.js';
import {
  branchName,
  buildCiStatus,
  combineCi,
  isClosedState,
  mapBuild,
  mapCommitStatus,
  mapIdentityField,
  mapPullRequest,
  mapRepo,
  mapUser,
  mapWorkItem,
  remoteToId,
  reviewStateOf,
  splitTags,
  stripUserInfo,
  valueObjects,
  type MapEnv,
} from './mappers.js';
import { locate } from './remote-path.js';

const env: MapEnv = { host: 'dev.azure.com', root: 'https://dev.azure.com' };
const base = (() => {
  const l = locate({ host: 'dev.azure.com', owner: 'acme/Web', name: 'app' }, env.root);
  if (l === undefined) throw new Error('location');
  return l;
})();
const obj = (name: string) => asObject(recorded(name)) ?? {};

describe('golden: recorded payloads', () => {
  it('maps a repository', () => {
    expectGolden('repository', mapRepo(obj('repository'), 'acme', env));
  });

  it('maps a public fork living in another project, with its parent', () => {
    expectGolden('repository-fork', mapRepo(obj('repository-fork'), 'acme', env));
  });

  it('maps an active pull request with reviewers, labels and a team reviewer', () => {
    expectGolden('pull-request-active', mapPullRequest(obj('pull-request-active'), base, env));
  });

  it('maps a completed draft fork pull request', () => {
    expectGolden(
      'pull-request-fork-completed',
      mapPullRequest(obj('pull-request-fork-completed'), base, env),
    );
  });

  it('maps an abandoned pull request whose fork was deleted', () => {
    expectGolden(
      'pull-request-abandoned-deleted-fork',
      mapPullRequest(obj('pull-request-abandoned-deleted-fork'), base, env),
    );
  });

  it('maps a work item with HTML description, tags and assignee', () => {
    expectGolden('work-item', mapWorkItem(obj('work-item'), base));
  });

  it('maps a work item with legacy string identities and no state category', () => {
    expectGolden('work-item-legacy', mapWorkItem(obj('work-item-legacy'), base));
  });

  it('maps the CI status of a commit (latest status per context, builds)', () => {
    const checks = valueObjects(recorded('commit-statuses')).map(mapCommitStatus);
    const builds = valueObjects(recorded('builds')).map(mapBuild);
    expectGolden('ci-checks', {
      checks,
      builds,
      combined: combineCi([...checks, ...builds].filter((c) => c !== undefined)),
    });
  });
});

describe('mapPullRequest', () => {
  const pr = (patch: Record<string, unknown>) =>
    mapPullRequest({ ...obj('pull-request-active'), ...patch }, base, env);

  it('requires a positive integer id', () => {
    for (const id of [undefined, 0, -1, 1.5, '7', null])
      expect(pr({ pullRequestId: id })).toBeUndefined();
  });

  it('tolerates a nearly empty payload', () => {
    const p = mapPullRequest({ pullRequestId: 5 }, base, env);
    expect(p).toMatchObject({
      number: 5,
      title: '',
      body: '',
      state: 'open',
      draft: false,
      labels: [],
      reviewers: [],
      reviewState: 'none',
      mergeable: null,
      createdAt: 0,
    });
    expect(p?.head.sha).toBe('0'.repeat(40));
    expect(p?.author.login).toBe('unknown');
  });

  it.each([
    ['active', 'open'],
    ['completed', 'merged'],
    ['abandoned', 'closed'],
    ['somethingNew', 'open'],
  ])('maps status %s to %s', (status, state) => {
    expect(pr({ status })?.state).toBe(state);
  });

  it.each([
    ['succeeded', true],
    ['conflicts', false],
    ['failure', false],
    ['rejectedByPolicy', false],
    ['queued', null],
    ['notSet', null],
  ])('maps mergeStatus %s to mergeable=%s for open pull requests', (mergeStatus, expected) => {
    expect(pr({ mergeStatus })?.mergeable).toBe(expected);
  });

  it('does not report mergeability for closed pull requests', () => {
    expect(pr({ status: 'completed', closedDate: '2024-03-01T10:00:00Z' })?.mergeable).toBeNull();
  });

  it('builds the web URL from the location, not from API URLs', () => {
    expect(pr({})?.webUrl).toBe('https://dev.azure.com/acme/Web/_git/app/pullrequest/1234');
  });

  it('has no checkout ref, assignees or credentials in clone URLs', () => {
    const p = pr({});
    expect(p).not.toHaveProperty('checkoutRef');
    expect(p?.assignees).toEqual([]);
    expect(JSON.stringify(p)).not.toContain('acme@');
  });

  it('drops inactive labels and team reviewers from the lists', () => {
    const p = pr({});
    expect(p?.labels).toEqual(['ui']);
    expect(p?.reviewers.map((r) => r.login)).toEqual(['grace@example.com', 'alan@example.com']);
  });

  it('names the fork on the head side and null when the fork is unresolvable', () => {
    const fork = mapPullRequest(obj('pull-request-fork-completed'), base, env);
    expect(fork?.head.repo).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Other Project',
      name: 'app-fork',
    });
    const gone = mapPullRequest(obj('pull-request-abandoned-deleted-fork'), base, env);
    expect(gone?.head.cloneUrl).toBeNull();
    expect(gone?.head.repo).toBeNull();
  });
});

describe('reviewStateOf', () => {
  const r = (...votes: number[]) => votes.map((vote) => ({ vote }));
  it.each([
    [[], 'none'],
    [[0], 'reviewRequired'],
    [[0, 0], 'reviewRequired'],
    [[10], 'approved'],
    [[5], 'approved'],
    [[10, 0], 'approved'],
    [[10, -5], 'changesRequested'],
    [[-10], 'changesRequested'],
    [[-5, 10, 10], 'changesRequested'],
  ] as const)('votes %j -> %s', (votes, expected) => {
    expect(reviewStateOf(r(...votes))).toBe(expected);
  });

  it('a negative vote always wins, an approval needs no negative (property)', () => {
    fc.assert(
      fc.property(fc.array(fc.constantFrom(-10, -5, 0, 5, 10), { maxLength: 8 }), (votes) => {
        const s = reviewStateOf(r(...votes));
        if (votes.length === 0) expect(s).toBe('none');
        else if (votes.some((v) => v < 0)) expect(s).toBe('changesRequested');
        else if (votes.some((v) => v > 0)) expect(s).toBe('approved');
        else expect(s).toBe('reviewRequired');
      }),
    );
  });
});

describe('mapRepo', () => {
  it('needs a name and a project', () => {
    expect(mapRepo({ name: 'x' }, 'acme', env)).toBeUndefined();
    expect(mapRepo({ project: { name: 'p' } }, 'acme', env)).toBeUndefined();
  });

  it('treats empty repositories (no default branch) and non-public projects as private', () => {
    const r = mapRepo({ name: 'x', project: { name: 'p' } }, 'acme', env);
    expect(r).toMatchObject({
      defaultBranch: null,
      private: true,
      fork: false,
      parent: null,
      updatedAt: 0,
      sshCloneUrl: null,
    });
    expect(r?.webUrl).toBe('https://dev.azure.com/acme/p/_git/x');
  });

  it('uses the server host and root of self-hosted connections', () => {
    const r = mapRepo({ name: 'x', project: { name: 'p' } }, 'DefaultCollection', {
      host: 'tfs.example.com',
      root: 'https://tfs.example.com/tfs',
    });
    expect(r?.id).toEqual({ host: 'tfs.example.com', owner: 'DefaultCollection/p', name: 'x' });
    expect(r?.webUrl).toBe('https://tfs.example.com/tfs/DefaultCollection/p/_git/x');
  });
});

describe('small mappers', () => {
  it('strips branch prefixes', () => {
    expect(branchName('refs/heads/a/b')).toBe('a/b');
    expect(branchName('refs/tags/v1')).toBe('refs/tags/v1');
    expect(branchName('plain')).toBe('plain');
  });

  it('strips user info from URLs and leaves non-URLs alone', () => {
    expect(stripUserInfo('https://acme:secret@dev.azure.com/acme/p/_git/r')).toBe(
      'https://dev.azure.com/acme/p/_git/r',
    );
    expect(stripUserInfo('not a url')).toBe('not a url');
  });

  it('parses users from identity objects and strings', () => {
    expect(mapUser({ uniqueName: 'a@b.c', displayName: 'Ann', imageUrl: 'u' })).toEqual({
      login: 'a@b.c',
      name: 'Ann',
      avatarUrl: 'u',
    });
    expect(mapUser({ displayName: 'Only Name' })).toEqual({ login: 'Only Name' });
    expect(mapUser({})).toBeUndefined();
    expect(mapUser(undefined)).toBeUndefined();
    expect(mapIdentityField('Ann <a@b.c>')).toEqual({ login: 'a@b.c', name: 'Ann' });
    expect(mapIdentityField('<a@b.c>')).toEqual({ login: 'a@b.c' });
    expect(mapIdentityField('plain')).toEqual({ login: 'plain' });
    expect(mapIdentityField('  ')).toBeUndefined();
    expect(mapIdentityField(5)).toBeUndefined();
  });

  it('resolves clone URLs to repository ids (HTTPS, SSH, junk)', () => {
    expect(remoteToId('https://acme@dev.azure.com/acme/Web/_git/app', env)).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Web',
      name: 'app',
    });
    expect(remoteToId('ssh://git@ssh.dev.azure.com/v3/acme/Web/app', env)).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Web',
      name: 'app',
    });
    expect(remoteToId('nonsense', env)).toBeUndefined();
    expect(remoteToId(undefined, env)).toBeUndefined();
  });

  it('classifies work item states by category, then by name', () => {
    expect(isClosedState('Active', 'Completed')).toBe(true);
    expect(isClosedState('Done', 'InProgress')).toBe(false);
    expect(isClosedState('Resolved', undefined)).toBe(true);
    expect(isClosedState('CLOSED', undefined)).toBe(true);
    expect(isClosedState('Active', undefined)).toBe(false);
    expect(isClosedState(undefined, undefined)).toBe(false);
  });

  it('splits tags, trimming and de-duplicating', () => {
    expect(splitTags('a; b;c;  ;a')).toEqual(['a', 'b', 'c']);
    expect(splitTags(undefined)).toEqual([]);
    expect(splitTags('')).toEqual([]);
  });

  it('hides work items of other projects and malformed items', () => {
    expect(mapWorkItem({ id: 1, fields: { 'System.TeamProject': 'Other' } }, base)).toBeUndefined();
    expect(mapWorkItem({ id: 1 }, base)).toBeUndefined();
    expect(mapWorkItem({ fields: {} }, base)).toBeUndefined();
    expect(mapWorkItem({ id: 1, fields: { 'System.TeamProject': 'web' } }, base)?.number).toBe(1);
  });

  it('combines CI states by severity', () => {
    const c = (...s: ('success' | 'failure' | 'pending' | 'error')[]) =>
      s.map((state) => ({ name: state, state, url: null }));
    expect(combineCi([])).toBe('none');
    expect(combineCi(c('success', 'success'))).toBe('success');
    expect(combineCi(c('success', 'pending'))).toBe('pending');
    expect(combineCi(c('pending', 'error'))).toBe('error');
    expect(combineCi(c('error', 'failure', 'success'))).toBe('failure');
    expect(buildCiStatus('abc', [], null)).toEqual({
      sha: 'abc',
      state: 'none',
      checks: [],
      url: null,
    });
  });

  it('skips statuses and builds it cannot interpret', () => {
    expect(mapCommitStatus({ state: 'notSet' })).toBeUndefined();
    expect(mapCommitStatus({ state: 'pending' })).toMatchObject({
      name: 'status',
      state: 'pending',
      url: null,
    });
    expect(mapBuild({ status: 'completed', result: 'succeeded' })).toBeUndefined();
    expect(
      mapBuild({ buildNumber: '1', status: 'completed', result: 'partiallySucceeded' })?.state,
    ).toBe('failure');
    expect(mapBuild({ buildNumber: '1', status: 'notStarted' })?.state).toBe('pending');
  });

  it('valueObjects ignores malformed collections', () => {
    expect(valueObjects(undefined)).toEqual([]);
    expect(valueObjects({ value: 'x' })).toEqual([]);
    expect(valueObjects({ value: [1, { a: 1 }, null] })).toEqual([{ a: 1 }]);
  });
});
