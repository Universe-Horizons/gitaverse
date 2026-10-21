/** Wire schema validation: shapes, limits, injection-prone syntax, strictness, unicode, binary. */
import { describe, expect, it } from 'vitest';

import {
  hasControl,
  maxBlameLines,
  maxTerminalWriteBytes,
  productivitySchemas,
  repoIdParam,
} from './schemas.js';

const m = productivitySchemas.methods;
const e = productivitySchemas.events;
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
    ['a\0b', true],
    ['a\x7fb', true],
    ['a b', false],
  ])('%j -> %s', (s, expected) => {
    expect(hasControl(s)).toBe(expected);
  });
});

describe('repository id', () => {
  it.each(['', 'x'.repeat(4097)])('refuses %j-ish', (s) => {
    expect(repoIdParam.safeParse(s).success).toBe(false);
  });

  it('every repo method refuses a missing or foreign-typed id and unknown members', () => {
    const repoMethods = Object.entries(m).filter(([, spec]) => 'repoId' in spec.params.shape);
    // The ones that require it (optional elsewhere): blame, authors, files, terminal.open
    const required = repoMethods.filter(([name]) =>
      /^(blame|authors|files|terminal\.open)/.test(name),
    );
    expect(required.map(([n]) => n).sort()).toEqual([
      'authors.list',
      'blame.file',
      'files.changedSince',
      'files.read',
      'files.version',
      'files.write',
      'terminal.open',
    ]);
    for (const [name, spec] of required) {
      expect(valid(spec.params, {}), name).toBe(false);
      expect(valid(spec.params, { repoId: 5 }), name).toBe(false);
      expect(valid(spec.params, { repoId, surprise: 1 }), name).toBe(false);
    }
  });

  it('every method refuses unknown members', () => {
    for (const [name, spec] of Object.entries(m)) {
      expect(valid(spec.params, { surprise: 1, repoId }), name).toBe(false);
    }
  });

  it('optional repository references are validated when present', () => {
    for (const name of ['search.rebuild', 'settings.get', 'settings.getAll'] as const) {
      const base = name === 'settings.get' ? { key: 'ui.theme' } : {};
      expect(valid(m[name].params, { ...base, repoId: '' }), name).toBe(false);
      expect(valid(m[name].params, { ...base, repoId }), name).toBe(true);
      expect(valid(m[name].params, base), name).toBe(true);
    }
  });
});

describe('blame.file', () => {
  const blame = (p: Record<string, unknown>) =>
    valid(m['blame.file'].params, { repoId, rev: 'HEAD', path: 'a.txt', ...p });

  it('accepts revisions, paths and options', () => {
    expect(blame({})).toBe(true);
    expect(blame({ rev: 'refs/heads/feat/x~2', path: 'dir/ünï 日本.txt' })).toBe(true);
    expect(blame({ ignoreWhitespace: true, moves: false, copies: true, lines: false })).toBe(true);
    expect(blame({ maxLines: 1 })).toBe(true);
    expect(blame({ maxLines: maxBlameLines })).toBe(true);
  });

  it.each(['', '-', '--contents=/etc/passwd', '-b', 'a\nb', 'a\0b', 'a'.repeat(1025)])(
    'refuses the revision %j',
    (rev) => {
      expect(blame({ rev })).toBe(false);
    },
  );

  it.each(['', 'a\0b', 'a\nb', 'a'.repeat(4097)])('refuses the path %j', (path) => {
    expect(blame({ path })).toBe(false);
  });

  it.each([0, -1, 1.5, maxBlameLines + 1, '5'])('refuses maxLines %j', (maxLines) => {
    expect(blame({ maxLines })).toBe(false);
  });
});

describe('search', () => {
  const q = (p: Record<string, unknown>) => valid(m['search.query'].params, p);

  it('takes any text up to 1024 code units, including unicode and empty text', () => {
    expect(q({ text: '' })).toBe(true);
    expect(q({ text: 'ünï 日本語 🎉' })).toBe(true);
    expect(q({ text: 'x'.repeat(1024) })).toBe(true);
    expect(q({ text: 'x'.repeat(1025) })).toBe(false);
    expect(q({})).toBe(false);
  });

  it('limits kinds and limit', () => {
    expect(q({ text: 'a', kinds: ['branch', 'tag'], limit: 1000 })).toBe(true);
    expect(q({ text: 'a', kinds: ['nope'] })).toBe(false);
    expect(q({ text: 'a', limit: 0 })).toBe(false);
    expect(q({ text: 'a', limit: 1001 })).toBe(false);
    expect(q({ text: 'a', limit: 1.5 })).toBe(false);
  });
});

describe('settings', () => {
  it('keys are bounded and control-free; values are free-form JSON', () => {
    const set = (p: Record<string, unknown>) => valid(m['settings.set'].params, p);
    expect(set({ key: 'ui.theme', value: 'dark' })).toBe(true);
    expect(set({ key: 'x'.repeat(100), value: { a: [1, 2, null] } })).toBe(true);
    expect(set({ key: 'x'.repeat(101), value: 1 })).toBe(false);
    expect(set({ key: '', value: 1 })).toBe(false);
    expect(set({ key: 'a\nb', value: 1 })).toBe(false);
  });

  it('keybinding imports are bounded', () => {
    expect(valid(m['keybindings.import'].params, { text: 'x'.repeat(1_000_000) })).toBe(true);
    expect(valid(m['keybindings.import'].params, { text: 'x'.repeat(1_000_001) })).toBe(false);
    expect(valid(m['keybindings.setUser'].params, { entries: new Array(5000).fill({}) })).toBe(
      true,
    );
    expect(valid(m['keybindings.setUser'].params, { entries: new Array(5001).fill({}) })).toBe(
      false,
    );
  });

  it('themes.active takes the OS colour scheme only', () => {
    expect(valid(m['themes.active'].params, { system: 'dark' })).toBe(true);
    expect(valid(m['themes.active'].params, { system: 'blue' })).toBe(false);
  });
});

describe('profiles', () => {
  it('create needs a name and validates identity, avatar and integrations', () => {
    const c = (p: Record<string, unknown>) => valid(m['profiles.create'].params, p);
    expect(c({ name: 'Work' })).toBe(true);
    expect(c({})).toBe(false);
    expect(c({ name: 'W', identity: { name: 'Ada', email: 'ada@example.test' } })).toBe(true);
    expect(c({ name: 'W', identity: { email: 'not an email' } })).toBe(false);
    expect(c({ name: 'W', identity: { surprise: 1 } })).toBe(false);
    expect(c({ name: 'W', avatar: { kind: 'url', url: 'javascript:alert(1)' } })).toBe(false);
    expect(c({ name: 'W', avatar: { kind: 'url', url: 'https://example.test/a.png' } })).toBe(true);
    expect(c({ name: 'W', integrations: [{ provider: 'github', accountId: 'acct-1' }] })).toBe(
      true,
    );
    expect(c({ name: 'W', integrations: [{ provider: 'GitHub!', accountId: 'a' }] })).toBe(false);
    expect(
      c({ name: 'W', integrations: [{ provider: 'github', accountId: 'a', token: 't' }] }),
    ).toBe(false);
    expect(c({ name: 'a\nb' })).toBe(false);
  });

  it('update takes a patch whose members are all optional', () => {
    const u = (p: Record<string, unknown>) => valid(m['profiles.update'].params, p);
    expect(u({ id: 'work', patch: {} })).toBe(true);
    expect(u({ id: 'work', patch: { gitconfigSync: true } })).toBe(true);
    expect(u({ id: 'work', patch: { name: '' } })).toBe(false);
    expect(u({ id: 'work' })).toBe(false);
  });
});

describe('workspaces', () => {
  it('colours are #rrggbb, ids and names are bounded', () => {
    const c = (p: Record<string, unknown>) => valid(m['workspaces.create'].params, p);
    expect(c({ name: 'A', color: '#aabbcc' })).toBe(true);
    expect(c({ name: 'A', color: 'red' })).toBe(false);
    expect(c({ name: 'A', color: '#abc' })).toBe(false);
    expect(c({ name: '' })).toBe(false);
    expect(c({ name: 'x'.repeat(257) })).toBe(false);
    const u = (patch: Record<string, unknown>) =>
      valid(m['workspaces.update'].params, { id: 'w', patch });
    expect(u({ color: null })).toBe(true);
    expect(u({ color: '#000000', hidden: true })).toBe(true);
  });

  it('paths refuse control characters', () => {
    for (const path of ['', 'a\0b', 'a\nb']) {
      expect(valid(m['workspaces.addRepo'].params, { workspaceId: 'w', path })).toBe(false);
      expect(valid(m['workspaces.syncFolder'].params, { path })).toBe(false);
      expect(valid(m['workspaces.importCodeWorkspace'].params, { path })).toBe(false);
      expect(valid(m['workspaces.relocate'].params, { repoId: 'r', newPath: path })).toBe(false);
    }
  });

  it('scan and concurrency limits', () => {
    const s = (p: Record<string, unknown>) =>
      valid(m['workspaces.syncFolder'].params, { path: '/x', ...p });
    expect(s({ maxDepth: 0, maxRepos: 1, maxDirectories: 1, includeHidden: true })).toBe(true);
    expect(s({ maxDepth: 33 })).toBe(false);
    expect(s({ maxRepos: 0 })).toBe(false);
    expect(s({ maxRepos: 10_001 })).toBe(false);
    const b = (p: Record<string, unknown>) =>
      valid(m['workspaces.bulk'].params, { action: 'fetch', workspaceId: 'w', ...p });
    expect(b({ concurrency: 16 })).toBe(true);
    expect(b({ concurrency: 17 })).toBe(false);
    expect(b({ concurrency: 0 })).toBe(false);
    expect(b({ action: 'push' })).toBe(false);
    expect(b({ pull: { mode: 'rebase', autostash: false } })).toBe(true);
    expect(b({ pull: { mode: 'octopus' } })).toBe(false);
    expect(b({ fetch: { remotes: 'all' } })).toBe(true);
    expect(b({ fetch: { remotes: ['origin', 'upstream'], prune: true } })).toBe(true);
    expect(b({ fetch: { remotes: [''] } })).toBe(false);
    expect(b({ fetch: { depth: 1 } })).toBe(false);
  });

  it('launchpad filters', () => {
    const l = (p: Record<string, unknown>) =>
      valid(m['launchpad.items'].params, { workspaceId: 'w', ...p });
    expect(l({ kinds: ['pr', 'issue', 'wip'], scope: 'mine', state: 'all', limit: 5000 })).toBe(
      true,
    );
    expect(l({ kinds: ['mr'] })).toBe(false);
    expect(l({ scope: 'everyone' })).toBe(false);
    expect(l({ limit: 5001 })).toBe(false);
    expect(l({ perPage: 101 })).toBe(false);
    expect(l({ maxPages: 21 })).toBe(false);
    expect(l({ text: 'x'.repeat(257) })).toBe(false);
  });
});

describe('files', () => {
  const w = (p: Record<string, unknown>) =>
    valid(m['files.write'].params, {
      repoId,
      path: 'a.txt',
      content: 'x',
      encoding: 'utf-8',
      eol: 'lf',
      ...p,
    });

  it('write: encodings, endings, expected version', () => {
    expect(w({})).toBe(true);
    for (const encoding of ['utf-8', 'utf-16le', 'utf-16be', 'latin1']) {
      expect(w({ encoding }), encoding).toBe(true);
    }
    expect(w({ encoding: 'binary' })).toBe(false);
    expect(w({ encoding: 'utf-32' })).toBe(false);
    for (const eol of ['lf', 'crlf', 'keep']) expect(w({ eol }), eol).toBe(true);
    expect(w({ eol: 'mixed' })).toBe(false);
    expect(w({ expected: null })).toBe(true);
    expect(w({ expected: { mtimeMs: 1.5, size: 3 } })).toBe(true);
    expect(w({ expected: { mtimeMs: -1, size: 3 } })).toBe(false);
    expect(w({ expected: { mtimeMs: 1, size: 3.5 } })).toBe(false);
    expect(w({ bom: true, stage: true })).toBe(true);
  });

  it('write: content keeps CRLF, NUL-free or not, unicode; bounded', () => {
    expect(w({ content: 'a\r\nb\r\n' })).toBe(true);
    expect(w({ content: 'ünï 日本語 🎉\u0000' })).toBe(true);
    expect(w({ content: '' })).toBe(true);
    expect(w({ content: 'x'.repeat(16 * 1024 * 1024 + 1) })).toBe(false);
  });

  it('paths refuse control characters; read caps are bounded', () => {
    for (const path of ['', 'a\0b', 'a\nb']) {
      expect(valid(m['files.read'].params, { repoId, path })).toBe(false);
      expect(valid(m['files.version'].params, { repoId, path })).toBe(false);
    }
    expect(valid(m['files.read'].params, { repoId, path: 'a', maxBytes: 0 })).toBe(false);
    expect(valid(m['files.read'].params, { repoId, path: 'a', encoding: 'binary' })).toBe(false);
    expect(valid(m['files.changedSince'].params, { repoId, path: 'a', seen: null })).toBe(true);
    expect(valid(m['files.changedSince'].params, { repoId, path: 'a' })).toBe(false);
  });
});

describe('terminal', () => {
  it('open: sizes and environment', () => {
    const o = (p: Record<string, unknown>) => valid(m['terminal.open'].params, { repoId, ...p });
    expect(o({})).toBe(true);
    expect(o({ cols: 80, rows: 24, env: { FOO: 'bar', _X1: '' } })).toBe(true);
    expect(o({ cols: 0 })).toBe(false);
    expect(o({ rows: 10_001 })).toBe(false);
    expect(o({ cols: 1.5 })).toBe(false);
    expect(o({ env: { '1BAD': 'x' } })).toBe(false);
    expect(o({ env: { 'A=B': 'x' } })).toBe(false);
    expect(o({ env: { A: 'x'.repeat(4097) } })).toBe(false);
    const many: Record<string, string> = {};
    for (let i = 0; i < 65; i++) many[`V${String(i)}`] = '1';
    expect(o({ env: many })).toBe(false);
    expect(o({ worktree: 'a\0b' })).toBe(false);
  });

  it('write: text or bytes, bounded', () => {
    const w = (data: unknown) => valid(m['terminal.write'].params, { id: 't', data });
    expect(w('ls\r')).toBe(true);
    expect(w('')).toBe(true);
    expect(w(new Uint8Array([0x1b, 0x5b, 0x41]))).toBe(true);
    expect(w('x'.repeat(maxTerminalWriteBytes))).toBe(true);
    expect(w('x'.repeat(maxTerminalWriteBytes + 1))).toBe(false);
    expect(w(new Uint8Array(maxTerminalWriteBytes + 1))).toBe(false);
    expect(w([1, 2])).toBe(false);
    expect(w(5)).toBe(false);
    expect(w(new Uint16Array(2))).toBe(false);
  });

  it('resize needs positive integer sizes', () => {
    const r = (cols: unknown, rows: unknown) =>
      valid(m['terminal.resize'].params, { id: 't', cols, rows });
    expect(r(80, 24)).toBe(true);
    expect(r(0, 24)).toBe(false);
    expect(r(80, -1)).toBe(false);
    expect(r(80, '24')).toBe(false);
  });
});

describe('notifications', () => {
  const n = (p: Record<string, unknown>) =>
    valid(m['notifications.notify'].params, {
      severity: 'info',
      source: 'plugin.x',
      message: { key: 'a.b', fallback: 'Hello' },
      ...p,
    });

  it('accepts a bounded notification', () => {
    expect(n({})).toBe(true);
    expect(n({ title: { key: 'a.t', fallback: 'T', params: { n: 1, s: 'x' } } })).toBe(true);
    expect(n({ dedupeKey: 'k', data: { a: 1, b: 'x', c: null, d: true } })).toBe(true);
  });

  it('refuses bad severity, source, keys, oversized data', () => {
    expect(n({ severity: 'fatal' })).toBe(false);
    expect(n({ source: '' })).toBe(false);
    expect(n({ source: 'has space' })).toBe(false);
    expect(n({ source: 'x'.repeat(101) })).toBe(false);
    expect(n({ message: { key: 'bad key!', fallback: 'x' } })).toBe(false);
    expect(n({ message: { key: 'a', fallback: '' } })).toBe(false);
    expect(n({ message: { key: 'a', fallback: 'x'.repeat(2001) } })).toBe(false);
    expect(n({ data: { nested: { a: 1 } } })).toBe(false);
    const big: Record<string, number> = {};
    for (let i = 0; i < 33; i++) big[`k${String(i)}`] = i;
    expect(n({ data: big })).toBe(false);
  });
});

describe('events', () => {
  it('terminal.data carries bytes, not text', () => {
    const ok = e['terminal.data'].safeParse({
      repoId,
      id: 't',
      data: new Uint8Array([104, 105]),
      offset: 0,
    });
    expect(ok.success).toBe(true);
    expect(e['terminal.data'].safeParse({ repoId, id: 't', data: 'hi', offset: 0 }).success).toBe(
      false,
    );
    expect(
      e['terminal.data'].safeParse({ repoId, id: 't', data: new Uint8Array(), offset: -1 }).success,
    ).toBe(false);
  });

  it('terminal.replay answers bytes', () => {
    const info = {
      id: 't',
      repoId,
      worktree: '/r',
      cwd: '/r',
      state: 'running',
      cols: 80,
      rows: 24,
      pid: 1,
      bufferedChars: 0,
    };
    expect(
      m['terminal.replay'].result.safeParse({
        info,
        data: new Uint8Array(),
        truncated: false,
        offset: 0,
      }).success,
    ).toBe(true);
    expect(
      m['terminal.replay'].result.safeParse({ info, data: '', truncated: false, offset: 0 })
        .success,
    ).toBe(false);
  });
});
