import { describe, expect, it } from 'vitest';

import { code, error, value } from './__fixtures__/harness.js';
import {
  checkRepoId,
  decodeCursor,
  encodeCursor,
  nextCursor,
  pageParams,
  projectPath,
  resolveBases,
  splitFullPath,
  webBase,
  withQuery,
} from './urls.js';

describe('resolveBases', () => {
  it('defaults to https on the host', () => {
    expect(value(resolveBases('GitLab.com'))).toEqual({
      web: 'https://gitlab.com',
      api: 'https://gitlab.com/api/v4',
    });
    expect(value(resolveBases('git.corp:8443')).api).toBe('https://git.corp:8443/api/v4');
    expect(value(resolveBases('[::1]:8080')).web).toBe('https://[::1]:8080');
  });

  it('accepts instance roots, relative URL roots and the API root itself', () => {
    expect(value(resolveBases('h', 'https://git.corp/')).web).toBe('https://git.corp');
    expect(value(resolveBases('h', 'https://git.corp/gitlab/')).api).toBe(
      'https://git.corp/gitlab/api/v4',
    );
    expect(value(resolveBases('h', 'https://git.corp/gitlab/api/v4/')).web).toBe(
      'https://git.corp/gitlab',
    );
    expect(value(resolveBases('h', 'http://10.0.0.5:8080')).web).toBe('http://10.0.0.5:8080');
  });

  it.each([
    ['not a url'],
    ['ftp://git.corp'],
    ['https://user:pw@git.corp'],
    ['https://git.corp/?x=1'],
    ['https://git.corp/#frag'],
    ['javascript:alert(1)'],
  ])('refuses base URL %s', (base) => {
    expect(code(resolveBases('h', base))).toBe('InvalidArgument');
  });

  it.each(['', 'bad host', 'a/b', 'x@y', 'host:99999x', '-'.repeat(1) + '$'])(
    'refuses host %j',
    (host) => {
      expect(code(resolveBases(host))).toBe('InvalidArgument');
    },
  );

  it('webBase is undefined for invalid input', () => {
    expect(webBase('gitlab.com')).toBe('https://gitlab.com');
    expect(webBase('x y')).toBeUndefined();
  });
});

describe('project paths', () => {
  it('encodes nested group paths into one segment', () => {
    expect(value(projectPath({ host: 'h', owner: 'a/b/c', name: 'r.js' }))).toBe(
      'projects/a%2Fb%2Fc%2Fr.js',
    );
  });

  it('encodes query, fragment, percent and unicode characters', () => {
    expect(value(projectPath({ host: 'h', owner: 'o?x#y', name: 'n%2F é' }))).toBe(
      `projects/${encodeURIComponent('o?x#y/n%2F é')}`,
    );
  });

  it.each([
    ['', 'n'],
    ['o', ''],
    ['..', 'n'],
    ['o', '..'],
    ['a//b', 'n'],
    ['/o', 'n'],
    ['o', 'n/'],
    ['o\\p', 'n'],
    ['o', 'n\u0000'],
    ['o', 'a\nb'],
    ['a/./b', 'n'],
  ])('refuses %j / %j', (owner, name) => {
    expect(code(checkRepoId({ host: 'h', owner, name }))).toBe('InvalidArgument');
  });

  it('refuses a name containing a slash', () => {
    expect(code(checkRepoId({ host: 'h', owner: 'o', name: 'a/b' }))).toBe('InvalidArgument');
  });

  it('splits a full path at the last slash', () => {
    expect(splitFullPath('h', 'a/b/c')).toEqual({ host: 'h', owner: 'a/b', name: 'c' });
    expect(splitFullPath('h', 'solo')).toBeUndefined();
    expect(splitFullPath('h', '/x')).toBeUndefined();
    expect(splitFullPath('h', 'x/')).toBeUndefined();
  });
});

describe('withQuery', () => {
  it('skips undefined and empty values and encodes the rest', () => {
    expect(withQuery('p', { a: 1, b: undefined, c: '', d: 'x y&z', e: false })).toBe(
      'p?a=1&d=x+y%26z&e=false',
    );
    expect(withQuery('p', {})).toBe('p');
  });
});

describe('cursors and paging', () => {
  it('round-trips and rejects foreign cursors', () => {
    expect(encodeCursor(3)).toBe('p3');
    expect(decodeCursor('p3')).toBe(3);
    for (const bad of ['', 'p0', 'p01', '3', 'p-1', 'p1e3', 'p1000000', 'P3', 'p3 ', 'p3\n']) {
      expect(decodeCursor(bad)).toBeUndefined();
    }
  });

  it('pageParams defaults, clamps and reports a bad cursor', () => {
    expect(value(pageParams(undefined))).toEqual({ page: 1, per_page: 30 });
    expect(value(pageParams({ perPage: 0 })).per_page).toBe(1);
    expect(value(pageParams({ perPage: 1000 })).per_page).toBe(100);
    expect(value(pageParams({ perPage: 12.9 })).per_page).toBe(12);
    expect(value(pageParams({ perPage: Number.NaN })).per_page).toBe(30);
    expect(value(pageParams({ cursor: 'p4' })).page).toBe(4);
    expect(error(pageParams({ cursor: 'junk' })).code).toBe('InvalidArgument');
  });

  it('nextCursor reads x-next-page strictly', () => {
    expect(nextCursor({ 'x-next-page': '2' })).toBe('p2');
    expect(nextCursor({ 'x-next-page': ' 7 ' })).toBe('p7');
    expect(nextCursor({ 'x-next-page': '' })).toBeNull();
    expect(nextCursor({})).toBeNull();
    expect(nextCursor({ 'x-next-page': '0' })).toBeNull();
    expect(nextCursor({ 'x-next-page': '2; drop' })).toBeNull();
    expect(nextCursor({ 'x-next-page': '99999999' })).toBeNull();
  });
});
