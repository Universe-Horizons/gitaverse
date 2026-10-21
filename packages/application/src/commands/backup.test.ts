import { afterEach, describe, expect, it } from 'vitest';

import { unsafeRepoPath } from '@git-averse/domain';
import type { CallOptions } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import { fakeRoot, text } from './__fixtures__/fake-git.js';
import { makeHarness, type Harness } from './__fixtures__/harness.js';
import { UndoBackupStrategy } from './backup.js';

let h: Harness | undefined;
afterEach(async () => {
  await h?.dispose();
  h = undefined;
});

const big = { includeIgnored: false, maxBytes: 1 << 20 };

/** `fs` with some methods replaced (the in-memory fake has private state, so no spreading). */
function delegate(fs: FileSystemPort, over: Partial<FileSystemPort>): FileSystemPort {
  return {
    readFile: (...a) => fs.readFile(...a),
    readText: (...a) => fs.readText(...a),
    writeFileAtomic: (...a) => fs.writeFileAtomic(...a),
    stat: (...a) => fs.stat(...a),
    readDir: (...a) => fs.readDir(...a),
    mkdirp: (...a) => fs.mkdirp(...a),
    remove: (...a) => fs.remove(...a),
    realpath: (...a) => fs.realpath(...a),
    rename: (...a) => fs.rename(...a),
    exists: (...a) => fs.exists(...a),
    ...over,
  };
}

async function setup(): Promise<Harness> {
  h = await makeHarness({ samples: false });
  h.fake.commitFiles({ 'a.txt': 'a\n', 'src/deep/b.txt': 'b\n', 'keep.txt': 'k\n' });
  return h;
}

/** Files of a backup commit, path → text. */
function filesOf(harness: Harness, commit: string): Record<string, string | undefined> {
  const obj = harness.fake.objects.get(commit);
  if (obj?.type !== 'commit') throw new Error('not a commit');
  const out: Record<string, string | undefined> = {};
  for (const [p, x] of harness.fake.flatten(obj.tree)) {
    const blob = harness.fake.objects.get(x.oid);
    out[p] = blob?.type === 'blob' ? text(blob.data) : undefined;
  }
  return out;
}

describe('UndoBackupStrategy', () => {
  it('returns null when nothing under the paths is dirty', async () => {
    const harness = await setup();
    const r = await harness.backup.capture(harness.context(), [{ path: '.' }], big);
    expect(r).toEqual({ ok: true, value: null });
    expect(await harness.backup.capture(harness.context(), [], big)).toEqual({
      ok: true,
      value: null,
    });
  });

  it('captures modified, staged-new and untracked files (unicode, spaces, nested), not clean ones', async () => {
    const harness = await setup();
    harness.fake.fs.seed({
      [`${fakeRoot}/a.txt`]: 'a changed\r\n',
      [`${fakeRoot}/src/deep/b.txt`]: 'b changed\n',
      [`${fakeRoot}/neu ü 😀.txt`]: 'untracked\n',
      [`${fakeRoot}/dir with space/x.md`]: 'x\n',
    });
    const r = await harness.backup.captureDetailed(harness.context(), [{ path: '.' }], big);
    expect(r.ok).toBe(true);
    if (!r.ok || r.value.kind !== 'captured') throw new Error('expected a backup');
    expect(r.value.paths).toEqual([
      'a.txt',
      'dir with space/x.md',
      'neu ü 😀.txt',
      'src/deep/b.txt',
    ]);
    expect(r.value.skipped).toEqual([]);
    expect(filesOf(harness, r.value.commit)).toEqual({
      'a.txt': 'a changed\r\n',
      'dir with space/x.md': 'x\n',
      'neu ü 😀.txt': 'untracked\n',
      'src/deep/b.txt': 'b changed\n',
    });
    const plain = await harness.backup.capture(harness.context(), [{ path: 'src' }], big);
    expect(plain.ok && plain.value !== null).toBe(true);
    if (plain.ok && plain.value !== null)
      expect(Object.keys(filesOf(harness, plain.value))).toEqual(['src/deep/b.txt']);
  });

  it('includes ignored files only when asked', async () => {
    const harness = await setup();
    harness.fake.ignored.add('build');
    harness.fake.fs.seed({ [`${fakeRoot}/build/out.bin`]: new Uint8Array([0, 1, 2, 255]) });
    const without = await harness.backup.capture(harness.context(), [{ path: '.' }], big);
    expect(without).toEqual({ ok: true, value: null });
    const withIgnored = await harness.backup.capture(harness.context(), [{ path: '.' }], {
      ...big,
      includeIgnored: true,
    });
    if (!withIgnored.ok || withIgnored.value === null) throw new Error('expected a backup');
    const obj = harness.fake.objects.get(withIgnored.value);
    if (obj?.type !== 'commit') throw new Error('commit');
    const entry = harness.fake.flatten(obj.tree).get('build/out.bin');
    const blob = entry === undefined ? undefined : harness.fake.objects.get(entry.oid);
    expect(blob?.type === 'blob' ? [...blob.data] : undefined).toEqual([0, 1, 2, 255]);
  });

  it('keeps the executable bit', async () => {
    const harness = await setup();
    harness.fake.fs.seed({ [`${fakeRoot}/run.sh`]: '#!/bin/sh\n' });
    harness.fake.fs.chmod(`${fakeRoot}/run.sh`, 0o755);
    const r = await harness.backup.capture(harness.context(), [{ path: 'run.sh' }], big);
    if (!r.ok || r.value === null) throw new Error('expected a backup');
    const obj = harness.fake.objects.get(r.value);
    if (obj?.type !== 'commit') throw new Error('commit');
    expect(harness.fake.flatten(obj.tree).get('run.sh')?.mode).toBe('100755');
  });

  it('skips deleted files, directories, lossy names and files that vanish', async () => {
    const harness = await setup();
    await harness.fake.fs.remove(`${fakeRoot}/keep.txt`, { recursive: false });
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'changed\n' });
    const ctx = harness.context();
    const engine = ctx.engine;
    const status = engine.status.status.bind(engine.status);
    const r = await harness.backup.captureDetailed(
      {
        ...ctx,
        engine: {
          ...engine,
          status: {
            status: async (...a) => {
              const s = await status(...a);
              if (!s.ok) return s;
              const extra = s.value.entries.map((e) => e);
              const lossy = { ...extra[0], path: 'lossy�.txt', pathLossy: true };
              const gone = {
                ...extra[0],
                path: 'vanished.txt',
                index: '?' as const,
                worktree: '?' as const,
              };
              const dir = { ...extra[0], path: 'src', index: '?' as const, worktree: '?' as const };
              const sub = {
                ...extra[0],
                path: 'sub',
                modes: { head: '160000', index: '160000', worktree: '160000' },
              };
              // Hand-made entries with plain-string paths, for the skip branches.
              return {
                ok: true,
                value: {
                  ...s.value,
                  entries: [...extra, lossy, gone, dir, sub] as typeof s.value.entries,
                },
              };
            },
          },
        },
      },
      [{ path: '.' }],
      big,
    );
    if (!r.ok || r.value.kind !== 'captured') throw new Error(JSON.stringify(r));
    // A directory entry (an untracked or ignored directory as a whole) is expanded.
    expect(r.value.paths).toEqual(['a.txt', 'src/deep/b.txt']);
    expect(r.value.skipped).toEqual(['lossy�.txt', 'vanished.txt']);
  });

  it('expands directories but skips nested repositories, links and invalid names', async () => {
    const harness = await setup();
    harness.fake.ignored.add('out');
    harness.fake.fs.seed({
      [`${fakeRoot}/out/a.log`]: 'a\n',
      [`${fakeRoot}/out/sub/b.log`]: 'b\n',
      [`${fakeRoot}/out/.git/HEAD`]: 'nested\n',
    });
    harness.fake.fs.symlink(`${fakeRoot}/out/link`, `${fakeRoot}/a.txt`);
    const ctx = harness.context();
    const status = ctx.engine.status.status.bind(ctx.engine.status);
    const withEntries = (extra: readonly { path: string }[]) => ({
      ...ctx,
      engine: {
        ...ctx.engine,
        status: {
          status: async (...a: Parameters<typeof status>) => {
            const st = await status(...a);
            if (!st.ok) return st;
            const template = {
              index: '!' as const,
              worktree: '!' as const,
              modes: { head: '000000', index: '000000', worktree: '000000' },
              pathLossy: false,
            };
            // Hand-made entries with plain-string paths, as a status port could report them.
            const entries = [
              ...st.value.entries,
              ...extra.map((e) => ({ ...template, ...e })),
            ] as typeof st.value.entries;
            return { ok: true as const, value: { ...st.value, entries } };
          },
        },
      },
    });
    const r = await harness.backup.captureDetailed(
      withEntries([{ path: 'out/' }, { path: '../escape' }]),
      [{ path: '.' }],
      { includeIgnored: true, maxBytes: 1 << 20 },
    );
    if (!r.ok || r.value.kind !== 'captured') throw new Error(JSON.stringify(r));
    expect(r.value.paths).toEqual(['out/a.log', 'out/sub/b.log']);
    expect(r.value.skipped).toEqual(['../escape']);
    harness.fake.fs.failNext('readDir', 'Io');
    const failed = await harness.backup.captureDetailed(
      withEntries([{ path: 'out' }]),
      [{ path: '.' }],
      { includeIgnored: true, maxBytes: 1 << 20 },
    );
    expect(failed.ok ? undefined : failed.error.code).toBe('Io');
    const ac = new AbortController();
    let reads = 0;
    const readDir = harness.fake.fs.readDir.bind(harness.fake.fs);
    const counting = new UndoBackupStrategy(
      delegate(harness.fake.fs, {
        readDir: async (...a: Parameters<typeof readDir>) => {
          reads++;
          ac.abort();
          return readDir(...a);
        },
      }),
    );
    const aborted = await counting.captureDetailed(
      { ...withEntries([{ path: 'out' }]), signal: ac.signal },
      [{ path: '.' }],
      { includeIgnored: true, maxBytes: 1 << 20 },
    );
    expect(aborted.ok ? undefined : aborted.error.code).toBe('Cancelled');
    expect(reads).toBe(1);
  });

  it('reports files over the size cap without storing anything', async () => {
    const harness = await setup();
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'x'.repeat(100) });
    const hashed = () => harness.fake.calls.filter((c) => c === 'refUpdate.hashObject').length;
    const objects = hashed();
    const r = await harness.backup.captureDetailed(harness.context(), [{ path: '.' }], {
      includeIgnored: false,
      maxBytes: 99,
    });
    expect(r).toEqual({ ok: true, value: { kind: 'tooLarge', bytes: 100, maxBytes: 99 } });
    expect(hashed()).toBe(objects);
    const capped = await harness.backup.capture(harness.context(), [{ path: '.' }], {
      includeIgnored: false,
      maxBytes: 99,
    });
    expect(capped).toEqual({ ok: true, value: null });
  });

  it('stops walking a directory once the size cap is passed', async () => {
    const harness = await setup();
    harness.fake.ignored.add('out');
    const files: Record<string, string> = {};
    for (let i = 0; i < 20; i++) {
      files[`${fakeRoot}/out/f${String(i).padStart(2, '0')}.log`] = 'x'.repeat(10);
    }
    harness.fake.fs.seed(files);
    let stats = 0;
    const stat = harness.fake.fs.stat.bind(harness.fake.fs);
    const counting = new UndoBackupStrategy(
      delegate(harness.fake.fs, {
        stat: (...a: Parameters<typeof stat>) => {
          stats++;
          return stat(...a);
        },
      }),
    );
    const ctx = harness.context();
    const status = ctx.engine.status.status.bind(ctx.engine.status);
    const asDirectory = {
      ...ctx,
      engine: {
        ...ctx.engine,
        status: {
          status: async (...a: Parameters<typeof status>) => {
            const st = await status(...a);
            if (!st.ok) return st;
            // One entry for the whole directory, as `status --ignored` reports it.
            const entry = {
              path: 'out',
              index: '!' as const,
              worktree: '!' as const,
              modes: { head: '000000', index: '000000', worktree: '000000' },
              pathLossy: false,
            };
            const entries = [entry] as unknown as typeof st.value.entries;
            return { ok: true as const, value: { ...st.value, entries } };
          },
        },
      },
    };
    const r = await counting.captureDetailed(asDirectory, [{ path: '.' }], {
      includeIgnored: true,
      maxBytes: 25,
    });
    expect(r).toEqual({ ok: true, value: { kind: 'tooLarge', bytes: 30, maxBytes: 25 } });
    // The directory and three files were examined, not all twenty.
    expect(stats).toBe(4);
    const fits = await counting.captureDetailed(asDirectory, [{ path: '.' }], {
      includeIgnored: true,
      maxBytes: 200,
    });
    expect(fits.ok && fits.value.kind === 'captured' ? fits.value.paths.length : undefined).toBe(
      20,
    );
  });

  it('returns null for a bare repository', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const bare = {
      ...ctx,
      session: { ...ctx.session, info: { ...ctx.session.info, worktree: null } },
    };
    // A copy of the session with a bare RepositoryInfo; the strategy only reads `info`.
    const r = await harness.backup.capture(bare, [{ path: '.' }], big);
    expect(r).toEqual({ ok: true, value: null });
  });

  it('propagates file system and object failures, and cancellation', async () => {
    const harness = await setup();
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'changed\n', [`${fakeRoot}/b.txt`]: 'new\n' });
    const ctx = harness.context();
    harness.fake.fs.failNext('stat', 'Io');
    expect((await harness.backup.capture(ctx, [{ path: '.' }], big)).ok).toBe(false);
    harness.fake.fs.failNext('readFile', 'Io');
    expect((await harness.backup.capture(ctx, [{ path: '.' }], big)).ok).toBe(false);
    harness.fake.fs.failNext('readFile', 'NotFound');
    const vanished = await harness.backup.captureDetailed(ctx, [{ path: '.' }], big);
    expect(
      vanished.ok && vanished.value.kind === 'captured' ? vanished.value.skipped : undefined,
    ).toEqual(['a.txt']);
    for (const m of [
      'refUpdate.hashObject',
      'refUpdate.mktree',
      'refUpdate.commitTree',
      'status.status',
    ]) {
      harness.fake.failNext(m, 'Io');
      const r = await harness.backup.capture(ctx, [{ path: '.' }], big);
      expect(r.ok ? undefined : r.error.code, m).toBe('Io');
    }
    harness.fake.fs.seed({ [`${fakeRoot}/src/n.txt`]: 'n\n' });
    harness.fake.failNext('refUpdate.mktree', 'Io');
    const nested = await harness.backup.capture(ctx, [{ path: '.' }], big);
    expect(nested.ok).toBe(false);
    const ac = new AbortController();
    ac.abort();
    const aborted = await harness.backup.capture(
      { ...ctx, signal: ac.signal },
      [{ path: '.' }],
      big,
    );
    expect(aborted.ok ? undefined : aborted.error.code).toBe('Cancelled');
    // Aborting between the size pass and the read pass.
    const ac2 = new AbortController();
    const statOnce = harness.fake.fs.stat.bind(harness.fake.fs);
    let stats = 0;
    const strategy = new UndoBackupStrategy(
      delegate(harness.fake.fs, {
        stat: async (p: string, o?: CallOptions) => {
          stats++;
          const r = await statOnce(p, o);
          if (stats === 2) ac2.abort();
          return r;
        },
      }),
    );
    const late = await strategy.capture({ ...ctx, signal: ac2.signal }, [{ path: '.' }], big);
    expect(late.ok ? undefined : late.error.code).toBe('Cancelled');
    expect(unsafeRepoPath(fakeRoot)).toBe(fakeRoot);
  });
});
