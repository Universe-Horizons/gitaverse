import { afterEach, describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';

import { drain, errCode, fakeRepo, unwrap } from '../read/__fixtures__/helpers.js';

import { hunk, porcelain, unitBlame, type UnitBlame } from './__fixtures__/unit.js';

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;
const A = 'a'.repeat(40);
const B = 'b'.repeat(40);
const text = porcelain([hunk(A, 1, ['x', 'y']), hunk(B, 3, ['z'])]);

describe('createGitCliBlame (cache disabled): argv', () => {
  let u: UnitBlame;
  afterEach(() => {
    u.spawner.verifyAllConsumed();
  });

  it('runs blame --porcelain <rev> -- <path> read-only, without --end-of-options', async () => {
    u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout(text);
    const got = await drain(u.blame.blame(fakeRepo(), rev('v1.0'), path('src/a b.ts'), {}));
    expect(got.map((h) => h.lines)).toEqual([['x', 'y'], ['z']]);
    expect(u.args(0)).toEqual(['blame', '--porcelain', 'v1.0', '--', 'src/a b.ts']);
    expect(u.spawner.calls[0]?.args).toContain('--literal-pathspecs');
    expect(u.spawner.calls[0]?.spec.env['GIT_OPTIONAL_LOCKS']).toBe('0');
  });

  it.each([
    [{ ignoreWhitespace: true }, ['-w']],
    [{ moves: true }, ['-M']],
    [{ copies: true }, ['-C']],
    [{ ignoreWhitespace: true, moves: true, copies: true }, ['-w', '-M', '-C']],
    [{ ignoreWhitespace: false, moves: false, copies: false }, []],
  ])('maps options %j to flags %j', async (opts, flags) => {
    u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout('');
    await drain(u.blame.blame(fakeRepo(), rev('HEAD'), path('f'), opts));
    expect(u.args(0)).toEqual(['blame', '--porcelain', ...flags, 'HEAD', '--', 'f']);
  });

  it('keeps hostile paths after -- and literal', async () => {
    u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout('').persist();
    for (const p of ['--output=/tmp/x', '-p', ':(top)x', '$(rm -rf)', 'a\nb', '*.ts', '-']) {
      await drain(u.blame.blame(fakeRepo(), rev('HEAD'), path(p), {}));
    }
    for (const a of u.allArgs()) {
      const sep = a.indexOf('--');
      expect(sep).toBe(a.length - 2);
      expect(a.slice(0, sep)).toEqual(['blame', '--porcelain', 'HEAD']);
    }
    expect(u.args(0).at(-1)).toBe('--output=/tmp/x');
    // :(top) would be pathspec magic; the engine runs with --literal-pathspecs.
    expect(u.spawner.calls.every((c) => c.args.includes('--literal-pathspecs'))).toBe(true);
  });

  it('refuses option-looking revisions and NUL before spawning', async () => {
    u = unitBlame({ cacheMaxBytes: 0 });
    for (const bad of ['--output=x', '-p', 'a\0b', '']) {
      const s = u.blame.blame(fakeRepo(), bad as never, path('f'), {});
      await drain(s);
      expect(errCode(await s.completion)).toBe('InvalidArgument');
    }
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('refuses an empty path before spawning', async () => {
    u = unitBlame({ cacheMaxBytes: 0 });
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), '' as never, {});
    await drain(s);
    expect(errCode(await s.completion)).toBe('InvalidArgument');
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('does not spawn when the signal is already aborted', async () => {
    u = unitBlame({ cacheMaxBytes: 0 });
    const ac = new AbortController();
    ac.abort();
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f'), {}, { signal: ac.signal });
    await drain(s);
    expect(errCode(await s.completion)).toBe('Cancelled');
    expect(u.spawner.calls).toHaveLength(0);
  });
});

describe('createGitCliBlame: results and failures', () => {
  it('is lazy: nothing is spawned before the first read', () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.blame.blame(fakeRepo(), rev('HEAD'), path('f'), {});
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('streams hunks across arbitrary stdout chunking', async () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    const chunks: string[] = [];
    for (let i = 0; i < text.length; i += 7) chunks.push(text.slice(i, i + 7));
    u.spawner.on(['blame']).stdout(chunks);
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f.txt'), {});
    expect((await drain(s)).map((h) => h.finalStart)).toEqual([1, 3]);
    expect(unwrap(await s.completion)).toEqual({ count: 2, partial: false });
  });

  it('an empty file yields an empty stream', async () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout('');
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f'), {});
    expect(await drain(s)).toEqual([]);
    expect(unwrap(await s.completion)).toEqual({ count: 0, partial: false });
  });

  it.each([
    ["fatal: no such path 'x' in HEAD\n", 'NotFound'],
    ['fatal: no such ref: nope\n', 'UnknownRevision'],
  ])('classifies %j as %s', async (stderr, code) => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stderr(stderr).exit(128);
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('x'), {});
    expect(await drain(s)).toEqual([]);
    expect(errCode(await s.completion)).toBe(code);
  });

  it('a parse error stops the stream with ParseError and partial', async () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout(`${text}garbage\n`).hang();
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f.txt'), {});
    expect((await drain(s)).length).toBe(2);
    const done = await s.completion;
    expect(errCode(done)).toBe('ParseError');
    await new Promise((r) => setImmediate(r));
    expect(u.spawner.calls[0]?.killed).toBe('tree');
  });

  it('truncated output (git killed) is a ParseError, not a short file', async () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout(text.slice(0, text.length - 5));
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f.txt'), {});
    await drain(s);
    expect(errCode(await s.completion)).toBe('ParseError');
  });

  it('cancel() kills git', async () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout(text).hang();
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f.txt'), {});
    const it = s[Symbol.asyncIterator]();
    await it.next();
    s.cancel();
    expect(errCode(await s.completion)).toBe('Cancelled');
    expect(u.spawner.calls[0]?.killed).toBe('tree');
  });

  it('an abort signal during the run is reported as Cancelled', async () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).hang();
    const ac = new AbortController();
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f'), {}, { signal: ac.signal });
    const pending = s.completion;
    await new Promise((r) => setImmediate(r));
    ac.abort();
    expect(errCode(await pending)).toBe('Cancelled');
  });

  it('breaking out of the iteration stops git', async () => {
    const u = unitBlame({ cacheMaxBytes: 0 });
    u.spawner.on(['blame']).stdout(text).hang();
    const s = u.blame.blame(fakeRepo(), rev('HEAD'), path('f.txt'), {});
    for await (const h of s) {
      expect(h.finalStart).toBe(1);
      break;
    }
    await new Promise((r) => setImmediate(r));
    expect(u.spawner.calls[0]?.killed).toBe('tree');
  });
});
