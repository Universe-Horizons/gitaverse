/** Wire schema validation: shapes, limits, injection-prone syntax, strictness, unicode. */
import { describe, expect, it } from 'vitest';

import { hasControl, remoteSchemas, repoIdParam } from './schemas.js';

const m = remoteSchemas.methods;
const repoId = 'r-1';
const valid = (schema: { safeParse: (v: unknown) => { success: boolean } }, v: unknown) =>
  schema.safeParse(v).success;

describe('hasControl', () => {
  it.each([
    ['', false],
    ['plain', false],
    ['ünïcödé 日本語 🎉', false],
    ['a\tb', true],
    ['a\nb', true],
    ['a\rb', true],
    ['a\0b', true],
    ['a\x7fb', true],
    ['a\x1fb', true],
    ['a b', false],
  ])('%j -> %s', (s, expected) => {
    expect(hasControl(s)).toBe(expected);
  });
});

describe('repository id', () => {
  it.each(['', 'x'.repeat(4097)])('refuses %j-ish', (s) => {
    expect(repoIdParam.safeParse(s).success).toBe(false);
  });
});

describe('names, URLs and paths', () => {
  const add = (p: Record<string, unknown>) =>
    valid(m['remote.add'].params, { repoId, name: 'origin', url: 'https://h.test/r.git', ...p });

  it('accepts ordinary and unicode remote names, long but bounded', () => {
    expect(add({ name: 'origin' })).toBe(true);
    expect(add({ name: 'upstream-2' })).toBe(true);
    expect(add({ name: 'dépôt-日本' })).toBe(true);
    expect(add({ name: 'a'.repeat(255) })).toBe(true);
    expect(add({ name: 'a'.repeat(256) })).toBe(false);
    expect(add({ name: '' })).toBe(false);
  });

  it.each(['-o', '--upload-pack=x', '-', 'a\nb', 'a\0b', 'tab\tname', '\x7f'])(
    'refuses the remote name %j',
    (name) => {
      expect(add({ name })).toBe(false);
    },
  );

  it.each(['-u', '--config=core.sshCommand=evil', 'https://h/\nx', 'https://h/\0', ''])(
    'refuses the URL %j',
    (url) => {
      expect(add({ url })).toBe(false);
    },
  );

  it('accepts URLs of every transport and local paths', () => {
    for (const url of [
      'https://h.test/o/r.git',
      'ssh://git@h.test/o/r.git',
      'git@h.test:o/r.git',
      '/srv/r.git',
      'C:\\r.git',
      'file:///r.git',
      'http://127.0.0.1:8080/r',
      'https://h.test/ü/日本.git',
    ]) {
      expect(add({ url })).toBe(true);
    }
    expect(add({ url: 'https://h.test/' + 'a'.repeat(8192) })).toBe(false);
  });

  it('refuses branch and tag names that are options or hold control characters', () => {
    const push = (branch: string) => valid(m['push.run'].params, { repoId, branch });
    expect(push('feature/ü')).toBe(true);
    expect(push('-f')).toBe(false);
    expect(push('a\nb')).toBe(false);
    expect(push('')).toBe(false);
    expect(push('x'.repeat(1025))).toBe(false);
  });

  it('clone destination must be absolute (POSIX or Windows) without control characters', () => {
    const clone = (dest: string) =>
      valid(m['clone.run'].params, { url: 'https://h.test/r.git', dest });
    expect(clone('/work/r')).toBe(true);
    expect(clone('C:\\work\\r')).toBe(true);
    expect(clone('\\\\server\\share\\r')).toBe(true);
    expect(clone('work/r')).toBe(false);
    expect(clone('./r')).toBe(false);
    expect(clone('/work/\nr')).toBe(false);
    expect(clone('/work/\0r')).toBe(false);
    expect(clone('')).toBe(false);
  });
});

describe('limits and strictness', () => {
  it('rejects unknown keys in every parameter schema', () => {
    for (const [name, spec] of Object.entries(m)) {
      const params = spec.params as { safeParse: (v: unknown) => { success: boolean } };
      expect(params.safeParse({ repoId, __proto__x: 1, zzz: 1 }).success, name).toBe(false);
    }
  });

  it('fetch depth is a positive 31-bit integer', () => {
    const f = (depth: unknown) => valid(m['fetch.run'].params, { repoId, depth });
    expect(f(1)).toBe(true);
    expect(f(2_147_483_647)).toBe(true);
    for (const bad of [0, -1, 1.5, 2_147_483_648, Number.NaN, Infinity, '3'])
      expect(f(bad)).toBe(false);
  });

  it('autoFetch interval is 0..60 (fractions allowed)', () => {
    const f = (intervalMin: unknown) =>
      valid(m['autoFetch.configure'].params, { repoId, intervalMin });
    for (const ok of [0, 0.5, 5, 60]) expect(f(ok)).toBe(true);
    for (const bad of [-0.1, 60.1, Number.NaN, '5', null]) expect(f(bad)).toBe(false);
  });

  it('fetch remotes: "all" or a non-empty bounded list', () => {
    const f = (remotes: unknown) => valid(m['fetch.run'].params, { repoId, remotes });
    expect(f('all')).toBe(true);
    expect(f(['origin', 'up'])).toBe(true);
    expect(f([])).toBe(false);
    expect(f('origin')).toBe(false);
    expect(f(Array.from({ length: 1001 }, (_, i) => `r${String(i)}`))).toBe(false);
  });

  it('bounds the size of big lists (huge inputs are refused, not processed)', () => {
    const tags = (n: number) => Array.from({ length: n }, (_, i) => `v${String(i)}`);
    expect(valid(m['push.tags'].params, { repoId, tags: tags(100_000) })).toBe(true);
    expect(valid(m['push.tags'].params, { repoId, tags: tags(100_001) })).toBe(false);
    expect(valid(m['lfs.track'].params, { repoId, patterns: tags(1001) })).toBe(false);
    expect(
      valid(m['clone.run'].params, { url: 'https://h/r', dest: '/r', sparsePaths: tags(10_001) }),
    ).toBe(false);
  });

  it('push options: force is "lease" or false, setUpstream is a flag or a target', () => {
    const p = (extra: Record<string, unknown>) => valid(m['push.run'].params, { repoId, ...extra });
    expect(p({ force: 'lease' })).toBe(true);
    expect(p({ force: false })).toBe(true);
    expect(p({ force: true })).toBe(false);
    expect(p({ force: 'yes' })).toBe(false);
    expect(p({ setUpstream: true })).toBe(true);
    expect(p({ setUpstream: { remote: 'origin', branch: 'f' } })).toBe(true);
    expect(p({ setUpstream: { remote: '-x', branch: 'f' } })).toBe(false);
    expect(p({ setUpstream: { remote: 'origin' } })).toBe(false);
    expect(p({ expect: null })).toBe(true);
    expect(p({ expect: 'a'.repeat(40) })).toBe(true);
    expect(p({ expect: 'a\nb' })).toBe(false);
  });

  it('clone filter: the two named filters or a byte limit', () => {
    const c = (filter: unknown) =>
      valid(m['clone.run'].params, { url: 'https://h/r', dest: '/r', filter });
    expect(c('blob:none')).toBe(true);
    expect(c('tree:0')).toBe(true);
    expect(c({ blobLimitBytes: 0 })).toBe(true);
    expect(c({ blobLimitBytes: -1 })).toBe(false);
    expect(c({ blobLimitBytes: 1.5 })).toBe(false);
    expect(c('blob:limit=1m')).toBe(false);
  });

  it('commit-and-push requires a message and bounds co-authors', () => {
    const c = (commit: unknown) => valid(m['push.commitAndPush'].params, { repoId, commit });
    expect(c({ message: 'm' })).toBe(true);
    expect(c({ message: 'ünï\r\n\r\nbody with CRLF' })).toBe(true);
    expect(c({ message: '' })).toBe(false);
    expect(c({ message: 'a\0b' })).toBe(false);
    expect(
      c({
        message: 'm',
        coAuthors: Array.from({ length: 101 }, () => ({ name: 'n', email: 'e@x' })),
      }),
    ).toBe(false);
    expect(c({ message: 'm', coAuthors: [{ name: 'n', email: '' }] })).toBe(false);
  });

  it('credential answers have exactly three shapes', () => {
    const a = (answer: unknown) =>
      valid(m['credential.respond'].params, { requestId: 'cred-1', answer });
    expect(a(null)).toBe(true);
    expect(a({ accept: true })).toBe(true);
    expect(a({ username: 'u', password: 'p', remember: 'session' })).toBe(true);
    expect(a({ remember: 'forever' })).toBe(false);
    expect(a({ accept: 'yes' })).toBe(false);
    expect(a({ accept: true, password: 'x' })).toBe(false);
    expect(a(undefined)).toBe(false);
  });

  it('a validation failure never echoes the password it rejected', () => {
    const r = m['credential.respond'].params.safeParse({
      requestId: 'cred-1',
      answer: { password: 'secret-value-'.repeat(1000) },
    });
    expect(r.success).toBe(false);
    if (!r.success) expect(JSON.stringify(r.error.issues)).not.toContain('secret-value-');
  });

  it('proxy settings are strict and bounded', () => {
    const p = (settings: unknown) => valid(m['proxy.set'].params, { settings });
    expect(p(null)).toBe(true);
    expect(p({})).toBe(true);
    expect(p({ url: 'http://p:3128', noProxy: 'a,b', caInfo: '/ca.pem' })).toBe(true);
    expect(p({ url: '' })).toBe(false);
    expect(p({ verify: false })).toBe(false);
    expect(p({ url: 'x'.repeat(2049) })).toBe(false);
  });

  it('remote.refs: repoId is optional, patterns are bounded', () => {
    expect(valid(m['remote.refs'].params, { remote: 'https://h/r' })).toBe(true);
    expect(
      valid(m['remote.refs'].params, {
        remote: 'https://h/r',
        patterns: Array.from({ length: 1001 }, () => 'p'),
      }),
    ).toBe(false);
  });
});

describe('schema tables', () => {
  it('every method has params and result schemas and every event a payload schema', () => {
    for (const [name, spec] of Object.entries(m)) {
      expect(typeof spec.params.safeParse, name).toBe('function');
      expect(typeof spec.result.safeParse, name).toBe('function');
    }
    expect(Object.keys(remoteSchemas.events).sort()).toEqual([
      'autoFetch.failed',
      'autoFetch.finished',
      'autoFetch.started',
      'credential.requested',
      'credential.resolved',
      'network.progress',
    ]);
  });

  it('method names follow area.verb and do not collide with the local or read groups', () => {
    for (const name of Object.keys(m)) expect(name).toMatch(/^[a-z][A-Za-z]*\.[a-z][A-Za-z]*$/);
    const taken = [
      'commands',
      'undo',
      'staging',
      'commit',
      'branch',
      'tag',
      'stash',
      'history',
      'worktree',
      'submodule',
      'ignore',
      'init',
      'hooks',
      'signing',
      'repos',
      'graph',
      'appstate',
    ];
    for (const name of Object.keys(m)) expect(taken).not.toContain(name.split('.')[0]);
  });
});
