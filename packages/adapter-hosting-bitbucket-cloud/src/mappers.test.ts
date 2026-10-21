import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import {
  combineCi,
  httpsCloneUrl,
  mapCiState,
  mapCiStatus,
  mapIssue,
  mapIssueState,
  mapPrState,
  mapPullRequest,
  mapRepo,
  mapUser,
  repoIdOfFullName,
  reviewStateOf,
  stripUserInfo,
} from './mappers.js';

const golden = (name: string): Record<string, unknown> =>
  JSON.parse(
    readFileSync(fileURLToPath(new URL(`./__golden__/${name}`, import.meta.url)), 'utf8'),
  ) as Record<string, unknown>;

describe('golden payloads', () => {
  it('maps a recorded pull request, ignoring unknown fields', () => {
    expect(mapPullRequest('bitbucket.org', golden('pull-request.json'))).toEqual(
      golden('pull-request.expected.json'),
    );
  });

  it('maps a recorded repository (null description, no main branch, credentials in clone URL)', () => {
    expect(mapRepo('bitbucket.org', golden('repository.json'))).toEqual(
      golden('repository.expected.json'),
    );
  });
});

describe('ids and URLs', () => {
  it('splits full names on the last slash and rejects malformed ones', () => {
    expect(repoIdOfFullName('h', 'a/b')).toEqual({ host: 'h', owner: 'a', name: 'b' });
    expect(repoIdOfFullName('h', '{uuid}/b')).toEqual({ host: 'h', owner: '{uuid}', name: 'b' });
    for (const bad of [undefined, '', 'a', '/b', 'a/'])
      expect(repoIdOfFullName('h', bad)).toBeUndefined();
    expect(httpsCloneUrl({ host: 'bitbucket.org', owner: 'a', name: 'b' })).toBe(
      'https://bitbucket.org/a/b.git',
    );
  });

  it('stripUserInfo removes user and password, leaves other text alone', () => {
    expect(stripUserInfo('https://ann:pw@bitbucket.org/a/b.git')).toBe(
      'https://bitbucket.org/a/b.git',
    );
    expect(stripUserInfo('https://ann@bitbucket.org/a/b.git')).toBe(
      'https://bitbucket.org/a/b.git',
    );
    expect(stripUserInfo('git@bitbucket.org:a/b.git')).toBe('git@bitbucket.org:a/b.git');
  });
});

describe('users', () => {
  it('prefers nickname, then username, display name, account id, uuid', () => {
    expect(mapUser({ nickname: 'n', username: 'u', display_name: 'D' })?.login).toBe('n');
    expect(mapUser({ username: 'u' })?.login).toBe('u');
    expect(mapUser({ display_name: 'D' })?.login).toBe('D');
    expect(mapUser({ account_id: 'a' })?.login).toBe('a');
    expect(mapUser({ uuid: '{x}' })?.login).toBe('{x}');
    expect(mapUser({})).toBeUndefined();
    expect(mapUser({ nickname: '' })).toBeUndefined();
    expect(mapUser(undefined)).toBeUndefined();
    expect(mapUser({ nickname: 'n', display_name: 'n' })).toEqual({ login: 'n' });
  });
});

describe('states', () => {
  it('pull request states', () => {
    expect(
      ['OPEN', 'MERGED', 'DECLINED', 'SUPERSEDED', 'merged', 'x', undefined].map(mapPrState),
    ).toEqual(['open', 'merged', 'closed', 'closed', 'merged', 'open', 'open']);
  });

  it('issue states', () => {
    for (const s of ['new', 'open', 'on hold', 'weird', undefined])
      expect(mapIssueState(s)).toBe('open');
    for (const s of ['resolved', 'duplicate', 'invalid', 'wontfix', 'closed', 'RESOLVED'])
      expect(mapIssueState(s)).toBe('closed');
  });

  it('review state', () => {
    const r = (state: string | null, approved = false, role = 'REVIEWER') => ({
      role,
      state,
      approved,
    });
    expect(reviewStateOf([])).toBe('none');
    expect(reviewStateOf([r(null, false, 'PARTICIPANT')])).toBe('none');
    expect(reviewStateOf([r(null, true, 'PARTICIPANT')])).toBe('approved');
    expect(reviewStateOf([r('approved', true), r(null)])).toBe('reviewRequired');
    expect(reviewStateOf([r('approved', true), r('approved', true)])).toBe('approved');
    expect(reviewStateOf([r('approved', true), r('changes_requested')])).toBe('changesRequested');
    expect(
      reviewStateOf([r(null, false, 'PARTICIPANT'), r('changes_requested', false, 'PARTICIPANT')]),
    ).toBe('changesRequested');
  });

  it('CI states', () => {
    expect(
      ['SUCCESSFUL', 'FAILED', 'INPROGRESS', 'STOPPED', 'other', undefined].map(mapCiState),
    ).toEqual(['success', 'failure', 'pending', 'error', 'error', 'error']);
    expect(combineCi([])).toBe('none');
  });
});

describe('records', () => {
  it('a pull request without an id is dropped; missing parts get safe defaults', () => {
    expect(mapPullRequest('h', {})).toBeUndefined();
    const pr = mapPullRequest('h', { id: 3 });
    expect(pr).toMatchObject({
      number: 3,
      title: '',
      body: '',
      state: 'open',
      author: { login: 'unknown' },
      head: { ref: '', sha: '', repo: null, cloneUrl: null },
      createdAt: 0,
      webUrl: 'https://h',
    });
  });

  it('issues without reporter or links get defaults', () => {
    expect(mapIssue('h', { host: 'h', owner: 'o', name: 'n' }, {})).toBeUndefined();
    const i = mapIssue('h', { host: 'h', owner: 'o', name: 'n' }, { id: 7 });
    expect(i).toMatchObject({
      key: '#7',
      webUrl: 'https://h/o/n/issues/7',
      author: { login: 'unknown' },
      assignees: [],
    });
  });

  it('CI status keeps the newest entry per key and falls back to the name', () => {
    const s = mapCiStatus(
      'abc',
      [
        { key: 'k', name: 'First', state: 'FAILED', created_on: '2024-01-01T00:00:00Z' },
        {
          key: 'k',
          name: 'Second',
          state: 'SUCCESSFUL',
          created_on: '2024-01-02T00:00:00Z',
          description: '',
        },
        { name: 'noKey', state: 'INPROGRESS' },
      ],
      'u',
    );
    expect(s.checks.map((c) => [c.name, c.state, c.url])).toEqual([
      ['Second', 'success', null],
      ['noKey', 'pending', null],
    ]);
    expect(s.checks[0]).not.toHaveProperty('description');
    expect(s.state).toBe('pending');
    expect(s.url).toBe('u');
  });
});
