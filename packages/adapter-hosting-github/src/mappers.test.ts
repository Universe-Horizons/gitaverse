import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { render } from './__fixtures__/render.js';
import {
  buildCiStatus,
  combineCi,
  isPullRequestEntry,
  mapCheckRuns,
  mapIssue,
  mapPr,
  mapRepo,
  mapRepoId,
  mapStatuses,
  mapUser,
  mapUserOrGhost,
  prState,
  rec,
  reviewStateOf,
  seconds,
} from './mappers.js';

const golden = (name: string): unknown =>
  JSON.parse(
    readFileSync(join(dirname(fileURLToPath(import.meta.url)), '__golden__', name), 'utf8'),
  );

const val = <T>(r: { ok: boolean; value?: T; error?: unknown }): T => {
  if (!r.ok) throw new Error('expected Ok');
  return r.value as T;
};

describe('golden payloads', () => {
  it('pull request', () => {
    expect(val(mapPr(golden('pull-request.json'), 'github.com'))).toEqual(
      golden('pull-request.expected.json'),
    );
  });

  it('repository', () => {
    expect(val(mapRepo(golden('repository.json'), 'github.com'))).toEqual(
      golden('repository.expected.json'),
    );
  });

  it('issue', () => {
    expect(val(mapIssue(golden('issue.json')))).toEqual(golden('issue.expected.json'));
  });

  it('commit statuses skip entries without a context and map unknown states to error', () => {
    expect(mapStatuses(golden('combined-status.json'))).toEqual(
      golden('combined-status.expected.json'),
    );
  });

  it('check runs map every conclusion', () => {
    expect(mapCheckRuns(golden('check-runs.json'))).toEqual(golden('check-runs.expected.json'));
  });
});

describe('mapPr', () => {
  const base = golden('pull-request.json') as Record<string, unknown>;
  const withFields = (extra: Record<string, unknown>) => ({ ...base, ...extra });

  it('states: merged_at or merged wins, then closed, then open', () => {
    expect(prState({ state: 'open' })).toBe('open');
    expect(prState({ state: 'closed' })).toBe('closed');
    expect(prState({ state: 'closed', merged_at: '2020-01-01T00:00:00Z' })).toBe('merged');
    expect(prState({ state: 'closed', merged: true })).toBe('merged');
    expect(prState({ state: 'weird' })).toBe('open');
  });

  it('a deleted head fork gives a null repo and clone URL', () => {
    const pr = val(
      mapPr(withFields({ head: { ref: 'x', sha: 'abc1234', repo: null } }), 'github.com'),
    );
    expect(pr.head.repo).toBeNull();
    expect(pr.head.cloneUrl).toBeNull();
  });

  it('a deleted author is ghost; null body is empty; mergeable null stays null', () => {
    const pr = val(
      mapPr(
        withFields({
          user: null,
          body: null,
          mergeable: null,
          merged_at: null,
          merged: false,
          state: 'open',
        }),
        'github.com',
      ),
    );
    expect(pr.author.login).toBe('ghost');
    expect(pr.body).toBe('');
    expect(pr.mergeable).toBeNull();
    expect(pr.mergedAt).toBeNull();
  });

  it('carries the given review state', () => {
    expect(val(mapPr(base, 'github.com', 'approved')).reviewState).toBe('approved');
  });

  it('rejects payloads missing essentials with ParseError', () => {
    for (const bad of [
      null,
      [],
      'x',
      {},
      withFields({ number: '7' }),
      withFields({ number: 1.5 }),
      withFields({ head: null }),
      withFields({ base: { ref: 'a' } }),
      withFields({ html_url: undefined }),
    ]) {
      const r = mapPr(bad, 'github.com');
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('ParseError');
    }
  });

  it('keeps host as given on every repo id', () => {
    const pr = val(mapPr(base, 'ghe.example.com'));
    expect(pr.head.repo?.host).toBe('ghe.example.com');
  });

  it('survives extreme text and unicode', () => {
    const title = 'T'.repeat(300_000) + '\u{1F680}\u0000';
    expect(val(mapPr(withFields({ title }), 'github.com')).title).toBe(title);
  });
});

describe('mapRepo, mapRepoId, mapUser', () => {
  it('falls back to full_name when owner or name is absent', () => {
    expect(val(mapRepoId({ full_name: 'a/b' }, 'h'))).toEqual({ host: 'h', owner: 'a', name: 'b' });
    expect(val(mapRepoId({ name: 'b', full_name: 'a/b' }, 'h')).owner).toBe('a');
    expect(mapRepoId({ full_name: 'nobar' }, 'h').ok).toBe(false);
    expect(mapRepoId(null, 'h').ok).toBe(false);
    expect(mapRepoId({ owner: { login: '' }, name: 'x' }, 'h').ok).toBe(false);
    expect(mapRepoId({ owner: { login: 'a' }, name: '' }, 'h').ok).toBe(false);
  });

  it('repository without URLs is a ParseError; empty default branch is null', () => {
    const repo = golden('repository.json') as Record<string, unknown>;
    expect(mapRepo({ ...repo, html_url: undefined }, 'h').ok).toBe(false);
    expect(mapRepo({ ...repo, clone_url: undefined }, 'h').ok).toBe(false);
    expect(mapRepo(null, 'h').ok).toBe(false);
    const r = val(
      mapRepo({ ...repo, default_branch: '', ssh_url: '', parent: { owner: null } }, 'h'),
    );
    expect(r.defaultBranch).toBeNull();
    expect(r.sshCloneUrl).toBeNull();
    expect(r.parent).toBeNull();
  });

  it('users', () => {
    expect(val(mapUser({ login: 'a', name: 'A', avatar_url: 'u' }))).toEqual({
      login: 'a',
      name: 'A',
      avatarUrl: 'u',
    });
    expect(val(mapUser({ login: 'a', name: '', avatar_url: '' }))).toEqual({ login: 'a' });
    expect(mapUser({ login: '' }).ok).toBe(false);
    expect(mapUser(undefined).ok).toBe(false);
    expect(mapUserOrGhost(undefined)).toEqual({ login: 'ghost' });
  });
});

describe('issues and helpers', () => {
  it('issue payload essentials', () => {
    expect(mapIssue({ number: 'x' }).ok).toBe(false);
    expect(mapIssue({ number: 3 }).ok).toBe(false);
    expect(val(mapIssue({ number: 3, html_url: 'u', state: 'weird', user: null })).state).toBe(
      'open',
    );
  });

  it('isPullRequestEntry', () => {
    expect(isPullRequestEntry({ pull_request: {} })).toBe(true);
    expect(isPullRequestEntry({})).toBe(false);
    expect(isPullRequestEntry(null)).toBe(false);
  });

  it('seconds', () => {
    expect(seconds('2011-01-26T19:01:12Z')).toBe(1296068472);
    expect(seconds('2011-01-26T19:01:12.999Z')).toBe(1296068472);
    expect(seconds('garbage')).toBe(0);
    expect(seconds(null)).toBe(0);
    expect(seconds(12)).toBe(0);
  });

  it('rec', () => {
    expect(rec({})).toEqual({});
    expect(rec([])).toBeUndefined();
    expect(rec(null)).toBeUndefined();
    expect(rec('x')).toBeUndefined();
  });

  it('reviewStateOf', () => {
    expect(reviewStateOf('APPROVED')).toBe('approved');
    expect(reviewStateOf('CHANGES_REQUESTED')).toBe('changesRequested');
    expect(reviewStateOf('REVIEW_REQUIRED')).toBe('reviewRequired');
    expect(reviewStateOf(null)).toBe('none');
    expect(reviewStateOf('???')).toBe('none');
  });

  it('combineCi: worst wins, none when empty', () => {
    expect(combineCi([])).toBe('none');
    expect(combineCi(['success', 'success'])).toBe('success');
    expect(combineCi(['success', 'pending'])).toBe('pending');
    expect(combineCi(['pending', 'error'])).toBe('error');
    expect(combineCi(['error', 'failure', 'success'])).toBe('failure');
  });

  it('combineCi is order independent and bounded by its inputs', () => {
    const state = fc.constantFrom('success', 'failure', 'pending', 'error', 'none' as const);
    fc.assert(
      fc.property(fc.array(state, { maxLength: 8 }), (states) => {
        const a = combineCi(states);
        expect(combineCi([...states].reverse())).toBe(a);
        if (states.length > 0)
          expect(['success', 'failure', 'pending', 'error', 'none']).toContain(a);
      }),
    );
  });

  it('buildCiStatus', () => {
    const s = buildCiStatus('abc', [{ name: 'x', state: 'failure', url: null }], 'u');
    expect(s).toEqual({
      sha: 'abc',
      state: 'failure',
      checks: [{ name: 'x', state: 'failure', url: null }],
      url: 'u',
    });
    expect(buildCiStatus('abc', [], null).state).toBe('none');
  });

  it('render helper fills params', () => {
    const r = mapIssue({});
    if (!r.ok) expect(render(r.error)).toContain('number');
  });
});
