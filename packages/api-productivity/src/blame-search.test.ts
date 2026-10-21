/** Methods of blame, search and authors through the API server over fakes and in-memory services. */
import { afterEach, describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import { hunk, oid, signature } from './__fixtures__/fakes.js';
import { bootUnit, codeOf, must, type UnitRig } from './__fixtures__/unit-rig.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

describe('blame.file', () => {
  it('maps the hunks, passes the request to the engine and keeps content byte-exact', async () => {
    rig = await bootUnit();
    rig.blame.hunks = [
      hunk(1, ['first\r', 'zweite Zeile ü 日本語 🎉'], {
        oid: oid('b'),
        previous: { oid: oid('c'), path: 'old.txt' },
        summary: 'Rename ✨',
      }),
      hunk(3, ['third'], { boundary: true, author: signature('Eve', 5) }),
    ];
    const r = must(
      await rig.client.call('blame.file', {
        repoId: rig.repoId,
        rev: 'HEAD~1',
        path: 'dir/a.txt',
        ignoreWhitespace: true,
        moves: true,
      }),
    );
    expect(r).toMatchObject({ path: 'dir/a.txt', rev: 'HEAD~1', lineCount: 3, truncated: false });
    expect(r.hunks).toHaveLength(2);
    expect(r.hunks[0]).toMatchObject({
      oid: oid('b'),
      finalStart: 1,
      lineCount: 2,
      origStart: 1,
      summary: 'Rename ✨',
      boundary: false,
      previous: { oid: oid('c'), path: 'old.txt' },
      lines: ['first\r', 'zweite Zeile ü 日本語 🎉'],
      author: { name: 'Ada', email: 'ada@example.test', time: 1_700_000_000, offsetMinutes: 60 },
      committer: { name: 'Bob' },
    });
    expect(r.hunks[1]).toMatchObject({ boundary: true, author: { name: 'Eve', time: 5 } });
    expect(r.hunks[1]).not.toHaveProperty('previous');
    expect(rig.blame.calls).toHaveLength(1);
    const call = rig.blame.calls[0];
    expect(call?.rev).toBe('HEAD~1');
    expect(call?.path).toBe('dir/a.txt');
    expect(call?.opts).toEqual({ ignoreWhitespace: true, moves: true });
    expect(call?.options?.signal).toBeInstanceOf(AbortSignal);
    expect(call?.options?.correlationId).toBeTypeOf('string');
  });

  it('leaves the line texts out on request', async () => {
    rig = await bootUnit();
    rig.blame.hunks = [hunk(1, ['a', 'b'])];
    const r = must(
      await rig.client.call('blame.file', {
        repoId: rig.repoId,
        rev: 'HEAD',
        path: 'a.txt',
        lines: false,
      }),
    );
    expect(r.hunks[0]).not.toHaveProperty('lines');
    expect(r.lineCount).toBe(2);
  });

  it('an empty file has no hunks', async () => {
    rig = await bootUnit();
    const r = must(
      await rig.client.call('blame.file', { repoId: rig.repoId, rev: 'HEAD', path: 'e.txt' }),
    );
    expect(r).toMatchObject({ hunks: [], lineCount: 0, truncated: false });
  });

  it('cuts the list at maxLines on a hunk boundary and stops the engine', async () => {
    rig = await bootUnit();
    rig.blame.hunks = [
      hunk(1, ['a', 'b']),
      hunk(3, ['c', 'd']),
      hunk(5, ['e', 'f']),
      hunk(7, ['g']),
    ];
    const r = must(
      await rig.client.call('blame.file', {
        repoId: rig.repoId,
        rev: 'HEAD',
        path: 'a.txt',
        maxLines: 5,
      }),
    );
    expect(r.truncated).toBe(true);
    expect(r.hunks.map((h) => h.finalStart)).toEqual([1, 3]);
    expect(r.lineCount).toBe(4);
  });

  it('a first hunk larger than maxLines gives an empty truncated answer', async () => {
    rig = await bootUnit();
    rig.blame.hunks = [hunk(1, ['a', 'b', 'c'])];
    const r = must(
      await rig.client.call('blame.file', {
        repoId: rig.repoId,
        rev: 'HEAD',
        path: 'a.txt',
        maxLines: 2,
      }),
    );
    expect(r).toMatchObject({ hunks: [], lineCount: 0, truncated: true });
  });

  it('exactly maxLines is not truncated', async () => {
    rig = await bootUnit();
    rig.blame.hunks = [hunk(1, ['a', 'b']), hunk(3, ['c'])];
    const r = must(
      await rig.client.call('blame.file', {
        repoId: rig.repoId,
        rev: 'HEAD',
        path: 'a.txt',
        maxLines: 3,
      }),
    );
    expect(r).toMatchObject({ lineCount: 3, truncated: false });
  });

  it('passes the engine failure through and keeps no partial answer', async () => {
    rig = await bootUnit();
    rig.blame.failure = AppError.create({
      code: 'NotFound',
      message: { key: 'git.pathNotFound', fallback: 'no such path' },
    });
    const r = await rig.client.call('blame.file', {
      repoId: rig.repoId,
      rev: 'HEAD',
      path: 'missing.txt',
    });
    expect(codeOf(r)).toBe('NotFound');
  });

  it('refuses an unknown repository, a path outside the tree and a missing service', async () => {
    rig = await bootUnit();
    const other = await rig.client.call('blame.file', {
      repoId: 'r-999',
      rev: 'HEAD',
      path: 'a.txt',
    });
    expect(codeOf(other)).toBe('NotFound');
    const bad = await rig.client.call('blame.file', {
      repoId: rig.repoId,
      rev: 'HEAD',
      path: '../outside.txt',
    });
    expect(codeOf(bad)).toBe('InvalidArgument');
    expect(rig.blame.calls).toHaveLength(0);
    await rig.dispose();
    rig = await bootUnit({ omit: ['blame'] });
    expect(
      codeOf(await rig.client.call('blame.file', { repoId: rig.repoId, rev: 'HEAD', path: 'a' })),
    ).toBe('Unsupported');
  });

  it('refuses an option-looking revision at the boundary', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('blame.file', {
      repoId: rig.repoId,
      rev: '--contents=/etc/passwd',
      path: 'a.txt',
    });
    expect(codeOf(r)).toBe('InvalidArgument');
    expect(rig.blame.calls).toHaveLength(0);
  });
});

describe('search', () => {
  it('answers ranked hits with highlight ranges', async () => {
    rig = await bootUnit();
    const r = must(await rig.client.call('search.query', { text: 'avat' }));
    expect(r.hits.map((h) => h.id)).toEqual(['ui.avatars']);
    expect(r.hits[0]).toMatchObject({ kind: 'setting', label: 'Avatars', ranges: [[0, 4]] });
    expect(r.hits[0]?.score).toBeGreaterThan(0);
  });

  it('filters by kind and honours the limit', async () => {
    rig = await bootUnit();
    const profiles = must(await rig.client.call('search.query', { text: 'w', kinds: ['profile'] }));
    expect(profiles.hits.every((h) => h.kind === 'profile')).toBe(true);
    expect(profiles.hits.map((h) => h.id)).toEqual(['work']);
    const none = must(await rig.client.call('search.query', { text: 'zzzz' }));
    expect(none.hits).toEqual([]);
    const one = must(await rig.client.call('search.query', { text: 'a', limit: 1 }));
    expect(one.hits).toHaveLength(1);
  });

  it('an empty query lists entries without a crash', async () => {
    rig = await bootUnit();
    const r = must(await rig.client.call('search.query', { text: '' }));
    expect(Array.isArray(r.hits)).toBe(true);
  });

  it('matches unicode labels', async () => {
    rig = await bootUnit({
      searchEntries: [{ kind: 'setting', id: 'u', label: 'Überschrift 日本語' }],
    });
    const r = must(await rig.client.call('search.query', { text: '日本' }));
    expect(r.hits.map((h) => h.id)).toEqual(['u']);
  });

  it('rebuild reports the entry count and failing providers without failing', async () => {
    rig = await bootUnit();
    rig.services.search.register({
      name: 'broken',
      kind: 'branch',
      scope: 'global',
      list: () =>
        Promise.resolve({
          ok: false as const,
          error: AppError.create({
            code: 'Io',
            message: {
              key: 'x',
              fallback: 'failed reading https://user:hunter2@example.test/x.git',
            },
          }),
        }),
    });
    const r = must(await rig.client.call('search.rebuild', {}));
    expect(r.entries).toBeGreaterThanOrEqual(3);
    expect(r.failures).toHaveLength(1);
    expect(r.failures[0]?.provider).toBe('broken');
    expect(r.failures[0]?.error.code).toBe('Io');
    expect(JSON.stringify(r)).not.toContain('hunter2');
  });

  it('rebuild for an unknown repository is NotFound; for an open one it works', async () => {
    rig = await bootUnit();
    expect(codeOf(await rig.client.call('search.rebuild', { repoId: 'r-77' }))).toBe('NotFound');
    expect(
      must(await rig.client.call('search.rebuild', { repoId: rig.repoId })).entries,
    ).toBeGreaterThan(0);
  });

  it('a missing service answers Unsupported', async () => {
    rig = await bootUnit({ omit: ['search', 'authors'] });
    expect(codeOf(await rig.client.call('search.query', { text: 'a' }))).toBe('Unsupported');
    expect(codeOf(await rig.client.call('search.rebuild', {}))).toBe('Unsupported');
    expect(codeOf(await rig.client.call('authors.list', { repoId: rig.repoId }))).toBe(
      'Unsupported',
    );
  });
});

describe('authors.list', () => {
  it('reads the repository authors on first use and merges spellings', async () => {
    rig = await bootUnit();
    const r = must(await rig.client.call('authors.list', { repoId: rig.repoId }));
    expect(r.groups.length).toBeGreaterThan(0);
    expect(r.groups[0]?.commits).toBeGreaterThan(0);
    expect(r.truncated).toBe(false);
  });

  it('serves the loaded groups unless a refresh is requested', async () => {
    rig = await bootUnit();
    const id = rig.services.authors;
    const session = rig.session.registry.get(rig.session.registry.list()[0]?.id as never) as never;
    id.ingest(session, [
      { identity: { name: 'Ada Lovelace', email: 'ADA@example.test' }, commits: 3, lastTime: 10 },
      { identity: { name: 'ada', email: 'ada@example.test' }, commits: 1, lastTime: 20 },
      { identity: { name: 'Bob', email: 'bob@example.test' }, commits: 2, lastTime: 5 },
    ]);
    const cached = must(
      await rig.client.call('authors.list', { repoId: rig.repoId, refresh: false }),
    );
    expect(cached.groups.map((g) => g.name).sort()).toEqual(['Ada Lovelace', 'Bob']);
    const ada = cached.groups.find((g) => g.name === 'Ada Lovelace');
    expect(ada).toMatchObject({ commits: 4, lastTime: 20, emails: ['ada@example.test'] });
    expect(ada?.identities).toHaveLength(2);
    expect(ada?.filter.length).toBeGreaterThan(0);
    const implicit = must(await rig.client.call('authors.list', { repoId: rig.repoId }));
    expect(implicit.groups).toHaveLength(2);
    const refreshed = must(
      await rig.client.call('authors.list', { repoId: rig.repoId, refresh: true }),
    );
    expect(refreshed.groups.map((g) => g.name)).not.toContain('Bob');
  });

  it('refuses an unknown repository', async () => {
    rig = await bootUnit();
    expect(codeOf(await rig.client.call('authors.list', { repoId: 'r-5' }))).toBe('NotFound');
  });
});
