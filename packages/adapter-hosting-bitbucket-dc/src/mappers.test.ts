import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import {
  buildCiStatus,
  ciStateOf,
  combineCi,
  mapCiCheck,
  mapPullRequest,
  mapRepo,
  mapUser,
  mergeableOf,
  reviewStateOf,
} from './mappers.js';
import { MalformedResponse } from './util.js';

const dir = join(fileURLToPath(new URL('.', import.meta.url)), '__golden__');
const read = (name: string): unknown => JSON.parse(readFileSync(join(dir, name), 'utf8'));
const mc = { host: 'git.corp.example:8443', root: 'https://git.corp.example:8443/stash' };

describe('golden mapping of the 1.0 model', () => {
  it('maps a personal fork repository (userinfo stripped, browse suffix removed)', () => {
    expect(mapRepo(read('repo.input.json'), mc)).toEqual(read('repo.expected.json'));
  });

  it('maps an open pull request from a personal fork', () => {
    expect(mapPullRequest(read('pr-open.input.json'), mc)).toEqual(read('pr-open.expected.json'));
  });

  it('maps a merged draft pull request whose fork is gone', () => {
    expect(mapPullRequest(read('pr-merged-deleted-fork.input.json'), mc)).toEqual(
      read('pr-merged-deleted-fork.expected.json'),
    );
  });
});

describe('mapRepo', () => {
  const minimal = { slug: 's', project: { key: 'K' } };

  it('falls back to built links, private, no parent', () => {
    const r = mapRepo(minimal, mc);
    expect(r.private).toBe(true);
    expect(r.fork).toBe(false);
    expect(r.parent).toBeNull();
    expect(r.webUrl).toBe('https://git.corp.example:8443/stash/projects/K/repos/s');
    expect(r.httpsCloneUrl).toBe('https://git.corp.example:8443/stash/scm/k/s.git');
    expect(r.sshCloneUrl).toBeNull();
    expect(r.description).toBe('');
  });

  it('a public repository is not private', () => {
    expect(mapRepo({ ...minimal, public: true }, mc).private).toBe(false);
  });

  it.each([
    ['not an object', 'x'],
    ['no project', { slug: 's' }],
    ['no slug', { project: { key: 'K' } }],
    ['empty key', { slug: 's', project: { key: '' } }],
  ])('rejects a repository with %s', (_n, raw) => {
    expect(() => mapRepo(raw, mc)).toThrow(MalformedResponse);
  });
});

describe('mapPullRequest rejects broken input', () => {
  const ok = read('pr-open.input.json') as Record<string, unknown>;
  it.each([
    ['unknown state', { ...ok, state: 'WEIRD' }],
    ['zero id', { ...ok, id: 0 }],
    ['fractional id', { ...ok, id: 1.5 }],
    ['missing title', { ...ok, title: undefined }],
    ['missing fromRef', { ...ok, fromRef: undefined }],
    ['missing latestCommit', { ...ok, toRef: { id: 'refs/heads/main' } }],
    ['missing author', { ...ok, author: undefined }],
    ['reviewers not an array', { ...ok, reviewers: 'x' }],
  ])('%s', (_n, raw) => {
    expect(() => mapPullRequest(raw, mc)).toThrow(MalformedResponse);
  });

  it('a declined pull request is closed and has no mergedAt', () => {
    const p = mapPullRequest({ ...ok, state: 'DECLINED', closedDate: 1 }, mc);
    expect(p.state).toBe('closed');
    expect(p.mergedAt).toBeNull();
    expect(p.mergeable).toBeNull();
  });

  it('defaults updatedAt to createdAt and tolerates missing reviewers', () => {
    const rest = { ...ok };
    delete rest['reviewers'];
    delete rest['updatedDate'];
    const p = mapPullRequest(rest, mc);
    expect(p.updatedAt).toBe(p.createdAt);
    expect(p.reviewers).toEqual([]);
    expect(p.reviewState).toBe('none');
  });

  it('uses the ref id when displayId is absent and strips refs/heads', () => {
    const p = mapPullRequest(
      { ...ok, fromRef: { id: 'refs/heads/a/b', latestCommit: 'abc1234' } },
      mc,
    );
    expect(p.head.ref).toBe('a/b');
  });
});

describe('mapUser', () => {
  it('prefers name, keeps slug, makes relative avatars absolute', () => {
    const u = mapUser(
      { name: 'Ann.B', slug: 'ann.b', displayName: 'Ann', avatarUrl: '/users/ann/avatar.png?s=48' },
      mc,
    );
    expect(u).toEqual({
      login: 'Ann.B',
      slug: 'ann.b',
      name: 'Ann',
      avatarUrl: 'https://git.corp.example:8443/stash/users/ann/avatar.png?s=48',
    });
  });

  it('falls back to slug then email and rejects a nameless user', () => {
    expect(mapUser({ slug: 's' }, mc).login).toBe('s');
    expect(mapUser({ emailAddress: 'a@b.c' }, mc).login).toBe('a@b.c');
    expect(() => mapUser({}, mc)).toThrow(MalformedResponse);
    expect(() => mapUser(null, mc)).toThrow(MalformedResponse);
  });

  it('ignores a javascript: or empty avatar', () => {
    expect(mapUser({ name: 'a', avatarUrl: 'javascript:1' }, mc).avatarUrl).toBeUndefined();
    expect(mapUser({ name: 'a', avatarUrl: '' }, mc).avatarUrl).toBeUndefined();
  });
});

describe('review and merge state', () => {
  it('aggregates reviewers', () => {
    expect(reviewStateOf([])).toBe('none');
    expect(reviewStateOf([{ status: 'APPROVED' }, { approved: true }])).toBe('approved');
    expect(reviewStateOf([{ status: 'APPROVED' }, { status: 'UNAPPROVED' }])).toBe(
      'reviewRequired',
    );
    expect(reviewStateOf([{ status: 'APPROVED' }, { status: 'NEEDS_WORK' }])).toBe(
      'changesRequested',
    );
  });

  it('reads the merge outcome', () => {
    expect(mergeableOf({ mergeResult: { outcome: 'CLEAN' } })).toBe(true);
    expect(mergeableOf({ mergeResult: { outcome: 'CONFLICTED' } })).toBe(false);
    expect(mergeableOf({ mergeResult: { outcome: 'UNKNOWN' } })).toBeNull();
    expect(mergeableOf(undefined)).toBeNull();
  });
});

describe('CI mapping', () => {
  it('maps build states', () => {
    expect(ciStateOf('SUCCESSFUL')).toBe('success');
    expect(ciStateOf('FAILED')).toBe('failure');
    expect(ciStateOf('INPROGRESS')).toBe('pending');
    expect(ciStateOf('CANCELLED')).toBe('error');
    expect(ciStateOf(undefined)).toBe('error');
  });

  it('maps a check, falling back to the key and dropping non-http urls', () => {
    expect(
      mapCiCheck({ state: 'FAILED', key: 'k1', url: 'javascript:alert(1)', description: 'boom' }),
    ).toEqual({
      name: 'k1',
      state: 'failure',
      url: null,
      description: 'boom',
    });
    expect(() => mapCiCheck({ state: 'FAILED' })).toThrow(MalformedResponse);
  });

  it('combines with failure > error > pending > success', () => {
    const c = (state: 'success' | 'failure' | 'pending' | 'error') => ({
      name: state,
      state,
      url: null,
    });
    expect(combineCi([])).toBe('none');
    expect(combineCi([c('success')])).toBe('success');
    expect(combineCi([c('success'), c('pending')])).toBe('pending');
    expect(combineCi([c('pending'), c('error')])).toBe('error');
    expect(combineCi([c('error'), c('failure'), c('success')])).toBe('failure');
    expect(buildCiStatus('abc', [c('success')], 'https://x/y')).toEqual({
      sha: 'abc',
      state: 'success',
      checks: [c('success')],
      url: 'https://x/y',
    });
  });
});
