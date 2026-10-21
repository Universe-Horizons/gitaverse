/**
 * The `file.write` handler against an in-memory file system and scripted write ports: schema,
 * static contract, preconditions (symlinks, stale versions, encoding), execution with staging
 * and rollback, and the compare-and-swap refusals and restore paths of undo and redo.
 */
import { afterEach, describe, expect, it } from 'vitest';

import { unsafeOid } from '@git-averse/domain';
import { AppError, err, ok, type Result } from '@git-averse/kernel';
import { InMemoryFileSystem, scenarioBuilder } from '@git-averse/testing';

import type { RepoSnapshot } from '../commands/index.js';
import { done, unitContext, type UnitContext } from '../local/__fixtures__/unit.js';

import { fingerprint } from './fingerprint.js';
import { fileWriteHandler, fileWriteSchema, type FileWriteParams } from './handler.js';

const contexts: UnitContext[] = [];
afterEach(async () => {
  for (const c of contexts.splice(0)) await c.dispose();
});

const failure = (code: AppError['code']) =>
  err(AppError.create({ code, message: { key: `test.${code}`, fallback: code } }));

const base: FileWriteParams = {
  path: 'a.txt',
  content: 'new\n',
  encoding: 'utf-8',
  eol: 'keep',
  bom: false,
  stage: false,
};
const params = (over: Partial<FileWriteParams> = {}): FileWriteParams => ({ ...base, ...over });

async function setup(maxFileBytes?: number, signal?: AbortSignal) {
  const c = await unitContext(
    scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'old\n' } })
      .build(),
    signal === undefined ? {} : { signal },
  );
  contexts.push(c);
  const fs = new InMemoryFileSystem();
  fs.seedDir('/repo');
  fs.seedDir('/outside');
  fs.seed({ '/repo/a.txt': 'old\n' });
  const h = fileWriteHandler({ fs, ...(maxFileBytes === undefined ? {} : { maxFileBytes }) });
  const head = await c.ctx.engine.discovery.head(c.ctx.session.info);
  if (!head.ok) throw new Error('no head');
  return { c, fs, h, ctx: c.ctx, head: head.value };
}

function snapshot(
  head: Awaited<ReturnType<typeof setup>>['head'],
  over: Partial<RepoSnapshot> = {},
) {
  return {
    id: 'snap',
    worktree: '/repo',
    head,
    refs: unsafeOid('c'.repeat(40)),
    refsMode: 'list',
    indexCaptured: false,
    backupPaths: [],
    at: 0,
    commit: unsafeOid('d'.repeat(40)),
    warnings: [],
    ...over,
  } as unknown as RepoSnapshot;
}

function errorOf(r: Result<unknown>): AppError {
  if (r.ok) throw new Error('expected an error');
  return r.error;
}
function valueOf<T>(r: Result<T>): T {
  if (!r.ok)
    throw new Error(`${r.error.code} ${r.error.message.key} ${JSON.stringify(r.error.details)}`);
  return r.value;
}

const oldBytes = new TextEncoder().encode('old\n');
const newBytes = new TextEncoder().encode('new\n');

describe('schema', () => {
  const parse = (v: unknown) => fileWriteSchema.safeParse(v);

  it('fills the defaults and keeps expected', () => {
    const r = parse({ path: 'a', content: '', encoding: 'utf-8', eol: 'lf' });
    expect(r.success && r.data).toEqual({
      path: 'a',
      content: '',
      encoding: 'utf-8',
      eol: 'lf',
      bom: false,
      stage: false,
    });
    const e = parse({
      path: 'a',
      content: 'x',
      encoding: 'latin1',
      eol: 'keep',
      expected: { mtimeMs: 1.5, size: 0 },
    });
    expect(e.success && e.data.expected).toEqual({ mtimeMs: 1.5, size: 0 });
    const n = parse({ path: 'a', content: 'x', encoding: 'utf-8', eol: 'lf', expected: null });
    expect(n.success && n.data.expected).toBeNull();
  });

  it('rejects what must never reach the handler', () => {
    const ok1 = { path: 'a', content: 'x', encoding: 'utf-8', eol: 'lf' };
    for (const bad of [
      {},
      { ...ok1, path: '../x' },
      { ...ok1, path: '/abs' },
      { ...ok1, path: 'a\0b' },
      { ...ok1, path: '' },
      { ...ok1, content: 5 },
      { ...ok1, encoding: 'binary' },
      { ...ok1, encoding: 'utf8' },
      { ...ok1, eol: 'cr' },
      { ...ok1, stage: 'yes' },
      { ...ok1, expected: { mtimeMs: Number.NaN, size: 1 } },
      { ...ok1, expected: { mtimeMs: 1, size: -1 } },
      { ...ok1, expected: { mtimeMs: 1, size: 1.5 } },
      { ...ok1, expected: 7 },
    ]) {
      expect(parse(bad).success, JSON.stringify(bad)).toBe(false);
    }
  });
});

describe('static contract', () => {
  it('is an undoable, local, queued-only command usable during an operation', async () => {
    const { h } = await setup();
    expect(h).toMatchObject({
      type: 'file.write',
      kind: 'local',
      undoable: true,
      cancellable: 'queued-only',
      allowDuringOperation: true,
    });
  });

  it('touches the index only when staging, never refs, and backs up the file', async () => {
    const { h } = await setup();
    expect(h.touches(params())).toEqual(['worktree']);
    expect(h.touches(params({ stage: true }))).toEqual(['worktree', 'index']);
    expect(h.refsTouched(params())).toEqual([]);
    expect(h.discardsWorktree(params({ path: 'src/x.ts' }))).toEqual([{ path: 'src/x.ts' }]);
    expect(h.discardsIgnored(params())).toBe(true);
    expect(h.describe(params({ path: 'src/x.ts' }))).toEqual({
      key: 'files.write.describe',
      fallback: 'Save src/x.ts',
      params: { path: 'src/x.ts' },
    });
  });
});

describe('preconditions', () => {
  it('accepts a plain overwrite and a new file', async () => {
    const { h, ctx } = await setup();
    expect(valueOf(await h.preconditions(ctx, params()))).toEqual([]);
    expect(valueOf(await h.preconditions(ctx, params({ path: 'new/dir/b.txt' })))).toEqual([]);
  });

  it('refuses symbolic links, escapes, directories and .git', async () => {
    const { h, ctx, fs } = await setup();
    fs.seed({ '/outside/s.txt': 's' });
    fs.symlink('/repo/ln.txt', '/repo/a.txt');
    fs.symlink('/repo/out', '/outside');
    fs.seedDir('/repo/d');
    const key = async (path: string) =>
      errorOf(await h.preconditions(ctx, params({ path }))).message.key;
    expect(await key('ln.txt')).toBe('files.symlink');
    expect(await key('out/s.txt')).toBe('files.path.escape');
    expect(await key('out/new.txt')).toBe('files.path.escape');
    expect(await key('d')).toMatch(/^files\.(notAFile|path)/);
    expect(await key('.git/config')).toBe('files.path.gitDir');
    expect(await key('../x')).toMatch(/^files\.path/);
  });

  it('refuses text the encoding cannot hold and content over the cap', async () => {
    const { h, ctx } = await setup(4);
    expect(
      errorOf(await h.preconditions(ctx, params({ content: '日本', encoding: 'latin1' }))).message
        .key,
    ).toBe('files.unencodable');
    expect(errorOf(await h.preconditions(ctx, params({ content: '12345' }))).message.key).toBe(
      'files.tooLarge',
    );
  });

  describe('stale detection', () => {
    it('passes when size and mtime match, fails when either differs', async () => {
      const { h, ctx, fs } = await setup();
      const st = valueOf(await fs.stat('/repo/a.txt'));
      if (st === null) throw new Error('missing');
      const expected = { mtimeMs: st.mtimeMs, size: st.size };
      expect(valueOf(await h.preconditions(ctx, params({ expected })))).toEqual([]);
      const mtime = errorOf(
        await h.preconditions(
          ctx,
          params({ expected: { ...expected, mtimeMs: expected.mtimeMs + 1 } }),
        ),
      );
      expect(mtime).toMatchObject({
        code: 'Stale',
        retryable: false,
        details: { what: 'modified' },
      });
      const size = errorOf(
        await h.preconditions(ctx, params({ expected: { ...expected, size: expected.size + 1 } })),
      );
      expect(size.details).toMatchObject({ what: 'modified' });
    });

    it('detects deletion and creation', async () => {
      const { h, ctx } = await setup();
      const gone = errorOf(
        await h.preconditions(ctx, params({ path: 'gone.txt', expected: { mtimeMs: 0, size: 1 } })),
      );
      expect(gone).toMatchObject({ code: 'Stale', details: { what: 'deleted' } });
      const created = errorOf(await h.preconditions(ctx, params({ expected: null })));
      expect(created).toMatchObject({ code: 'Stale', details: { what: 'created' } });
      expect(
        valueOf(await h.preconditions(ctx, params({ path: 'fresh.txt', expected: null }))),
      ).toEqual([]);
    });

    it('is skipped when no version is expected', async () => {
      const { h, ctx, fs } = await setup();
      await fs.writeFileAtomic('/repo/a.txt', 'changed externally');
      expect(valueOf(await h.preconditions(ctx, params()))).toEqual([]);
    });
  });
});

describe('execute', () => {
  it('overwrites a file and reports what changed', async () => {
    const { h, ctx, fs } = await setup();
    const r = valueOf(await h.execute(ctx, params()));
    expect(fs.peekText('/repo/a.txt')).toBe('new\n');
    expect(r).toMatchObject({
      path: 'a.txt',
      created: false,
      changed: true,
      bytes: 4,
      staged: false,
      createdDirs: [],
      before: fingerprint(oldBytes),
      after: fingerprint(newBytes),
      indexAfter: null,
    });
    expect(r.version.size).toBe(4);
  });

  it('creates a file with its missing directories and lists them', async () => {
    const { h, ctx, fs } = await setup();
    const r = valueOf(await h.execute(ctx, params({ path: 'x/y/z.txt' })));
    expect(fs.peekText('/repo/x/y/z.txt')).toBe('new\n');
    expect(r).toMatchObject({ created: true, before: null, createdDirs: ['x', 'x/y'] });
  });

  it('leaves the file alone when the bytes are identical', async () => {
    const { h, ctx, fs } = await setup();
    const before = fs.writes.length;
    const r = valueOf(await h.execute(ctx, params({ content: 'old\n' })));
    expect(fs.writes.length).toBe(before);
    expect(r).toMatchObject({ changed: false, before: r.after });
  });

  it('applies encoding, BOM and line endings', async () => {
    const { h, ctx, fs } = await setup();
    valueOf(
      await h.execute(
        ctx,
        params({ content: 'a\nb', encoding: 'utf-16be', eol: 'crlf', bom: true }),
      ),
    );
    expect(Array.from(fs.peek('/repo/a.txt') ?? [])).toEqual([
      0xfe, 0xff, 0, 0x61, 0, 0x0d, 0, 0x0a, 0, 0x62,
    ]);
  });

  it('stages the file by literal path and records the resulting index tree', async () => {
    const { h, ctx, c } = await setup();
    const tree = unsafeOid('1'.repeat(40));
    c.write.workingTree.expectCall('stage').returns(done);
    c.write.refUpdate.expectCall('writeTree').returns(ok(tree));
    const r = valueOf(await h.execute(ctx, params({ stage: true, path: 'dir/ü file.txt' })));
    expect(c.write.workingTree.callsTo('stage')[0]?.[1]).toEqual([{ path: 'dir/ü file.txt' }]);
    expect(r).toMatchObject({ staged: true, indexAfter: tree });
  });

  it('records no index tree when the index cannot be written (unmerged paths remain)', async () => {
    const { h, ctx, c } = await setup();
    c.write.workingTree.expectCall('stage').returns(done);
    c.write.refUpdate.expectCall('writeTree').returns(failure('Conflict'));
    expect(valueOf(await h.execute(ctx, params({ stage: true }))).indexAfter).toBeNull();
  });

  describe('failures', () => {
    it('rolls an overwritten file back when staging fails and reports the staging error', async () => {
      const { h, ctx, c, fs } = await setup();
      c.write.workingTree.expectCall('stage').returns(failure('IndexLocked'));
      const e = errorOf(await h.execute(ctx, params({ stage: true })));
      expect(fs.peekText('/repo/a.txt')).toBe('old\n');
      expect(e).toMatchObject({
        code: 'IndexLocked',
        retryable: true,
        message: { key: 'files.stageFailed' },
        details: { rollback: 'ok', path: 'a.txt' },
      });
    });

    it('removes a newly created file and its directories when staging fails', async () => {
      const { h, ctx, c, fs } = await setup();
      c.write.workingTree.expectCall('stage').returns(failure('GitFailed'));
      errorOf(await h.execute(ctx, params({ stage: true, path: 'p/q/new.txt' })));
      expect(fs.list().map((e) => e.path)).not.toContain('/repo/p');
      expect(fs.peek('/repo/p/q/new.txt')).toBeUndefined();
    });

    it('reports a failed rollback', async () => {
      const { h, ctx, c, fs } = await setup();
      c.write.workingTree.expectCall('stage').returns(failure('IndexLocked'));
      const original = fs.writeFileAtomic.bind(fs);
      let writes = 0;
      fs.writeFileAtomic = (path, data, o) => {
        writes++;
        return writes === 1
          ? original(path, data, o)
          : Promise.resolve(
              failure('Io') as ReturnType<typeof original> extends Promise<infer R> ? R : never,
            );
      };
      const e = errorOf(await h.execute(ctx, params({ stage: true })));
      expect(e.details).toMatchObject({ rollback: 'failed' });
      // The new content stays, so the user does not lose the save either.
      expect(fs.peekText('/repo/a.txt')).toBe('new\n');
    });

    it('leaves nothing behind when the write itself fails', async () => {
      const { h, ctx, fs } = await setup();
      fs.failNext('writeFileAtomic', 'Io');
      const e = errorOf(await h.execute(ctx, params({ path: 'n/m/f.txt' })));
      expect(e.code).toBe('Io');
      expect(fs.list().map((x) => x.path)).not.toContain('/repo/n');
      fs.failNext('writeFileAtomic', 'Io');
      errorOf(await h.execute(ctx, params()));
      expect(fs.peekText('/repo/a.txt')).toBe('old\n');
    });

    it('passes a directory creation failure through', async () => {
      const { h, ctx, fs } = await setup();
      fs.failNext('mkdirp', 'Io');
      expect(errorOf(await h.execute(ctx, params({ path: 'd/e.txt' }))).code).toBe('Io');
    });

    it('refuses to overwrite a file above the cap', async () => {
      const { h, ctx, fs } = await setup(6);
      fs.seed({ '/repo/big.txt': 'x'.repeat(7) });
      expect(errorOf(await h.execute(ctx, params({ path: 'big.txt' }))).message.key).toBe(
        'files.tooLarge',
      );
    });

    it('refuses a directory or special target', async () => {
      const { h, ctx, fs } = await setup();
      fs.seedDir('/repo/dir');
      expect(errorOf(await h.execute(ctx, params({ path: 'dir' }))).code).toBe('InvalidArgument');
    });
  });
});

describe('undo', () => {
  async function afterWrite(over: Partial<FileWriteParams> = {}) {
    const s = await setup();
    const p = params(over);
    const stageTree = unsafeOid('2'.repeat(40));
    if (p.stage) {
      s.c.write.workingTree.expectCall('stage').returns(done);
      s.c.write.refUpdate.expectCall('writeTree').returns(ok(stageTree));
    }
    const r = valueOf(await s.h.execute(s.ctx, p));
    return { ...s, p, r, stageTree };
  }

  it('restores a dirty file from the backup commit', async () => {
    const { h, ctx, c, head, p, r } = await afterWrite();
    const backup = unsafeOid('b'.repeat(40));
    c.write.workingTree.expectCall('restore').returns(done);
    valueOf(await h.undo(ctx, p, snapshot(head, { backup, backupPaths: ['a.txt'] }), r));
    const call = c.write.workingTree.callsTo('restore')[0];
    expect(call?.[1]).toBe(backup);
    expect(call?.[2]).toEqual([{ path: 'a.txt' }]);
    expect(call?.[3]).toEqual({ staged: false, worktree: true });
  });

  it('checks a clean file out from the index when it was not in the backup', async () => {
    const { h, ctx, c, head, p, r } = await afterWrite();
    c.write.workingTree.expectCall('discard').returns(done);
    valueOf(await h.undo(ctx, p, snapshot(head), r));
    expect(c.write.workingTree.callsTo('discard')[0]?.[1]).toEqual([{ path: 'a.txt' }]);
    expect(c.write.workingTree.callsTo('discard')[0]?.[2]).toEqual({
      staged: false,
      worktree: true,
    });
  });

  it('deletes a created file and the directories the save created', async () => {
    const { h, ctx, head, p, r, fs } = await afterWrite({ path: 'm/n/f.txt' });
    valueOf(await h.undo(ctx, p, snapshot(head), r));
    expect(fs.peek('/repo/m/n/f.txt')).toBeUndefined();
    expect(fs.list().map((e) => e.path)).not.toContain('/repo/m');
  });

  it('keeps a created directory that has other content now', async () => {
    const { h, ctx, head, p, r, fs } = await afterWrite({ path: 'm/f.txt' });
    fs.seed({ '/repo/m/other.txt': 'mine' });
    valueOf(await h.undo(ctx, p, snapshot(head), r));
    expect(fs.peek('/repo/m/f.txt')).toBeUndefined();
    expect(fs.peekText('/repo/m/other.txt')).toBe('mine');
  });

  it('does nothing to the file when the save changed nothing', async () => {
    const { h, ctx, head, p, r, fs } = await afterWrite({ content: 'old\n' });
    const writes = fs.writes.length;
    valueOf(await h.undo(ctx, p, snapshot(head), r));
    expect(fs.writes.length).toBe(writes);
    expect(fs.peekText('/repo/a.txt')).toBe('old\n');
  });

  it('refuses when the file was edited after the save', async () => {
    const { h, ctx, head, p, r, fs } = await afterWrite();
    await fs.writeFileAtomic('/repo/a.txt', 'edited since');
    const e = errorOf(await h.undo(ctx, p, snapshot(head), r));
    expect(e).toMatchObject({ code: 'UndoConflict', details: { what: 'file' } });
    expect(fs.peekText('/repo/a.txt')).toBe('edited since');
  });

  it('refuses when the file was deleted after the save', async () => {
    const { h, ctx, head, p, r, fs } = await afterWrite();
    await fs.remove('/repo/a.txt', { recursive: false });
    expect(errorOf(await h.undo(ctx, p, snapshot(head), r)).code).toBe('UndoConflict');
  });

  it('refuses when HEAD moved', async () => {
    const { h, ctx, head, p, r } = await afterWrite();
    const moved = { ...head, oid: unsafeOid('9'.repeat(40)) };
    expect(errorOf(await h.undo(ctx, p, snapshot(moved), r))).toMatchObject({
      code: 'UndoConflict',
      details: { what: 'head' },
    });
  });

  it('refuses without a backup when one was needed but not taken', async () => {
    const { h, ctx, head, p, r } = await afterWrite();
    for (const code of ['undo.backupTooLarge', 'undo.backupUnavailable']) {
      const snap = snapshot(head, {
        warnings: [{ code, message: { key: 'x', fallback: 'x' } }],
      });
      expect(errorOf(await h.undo(ctx, p, snap, r)).message.key).toBe('files.undo.noBackup');
    }
  });

  it('does not need a backup for a created file or a no-op save', async () => {
    const warnings = [
      { code: 'undo.backupTooLarge', message: { key: 'x', fallback: 'x' } },
    ] as RepoSnapshot['warnings'];
    const created = await afterWrite({ path: 'fresh.txt' });
    valueOf(
      await created.h.undo(created.ctx, created.p, snapshot(created.head, { warnings }), created.r),
    );
    const noop = await afterWrite({ content: 'old\n' });
    valueOf(await noop.h.undo(noop.ctx, noop.p, snapshot(noop.head, { warnings }), noop.r));
  });

  describe('with staging', () => {
    it('restores the index from the snapshot before the file', async () => {
      const s = await afterWrite({ stage: true });
      const before = unsafeOid('3'.repeat(40));
      s.c.write.refUpdate.expectCall('writeTree').returns(ok(s.stageTree));
      s.c.write.refUpdate.expectCall('readTree').returns(done);
      s.c.write.workingTree.expectCall('discard').returns(done);
      valueOf(
        await s.h.undo(
          s.ctx,
          s.p,
          snapshot(s.head, { indexCaptured: true, indexTree: before }),
          s.r,
        ),
      );
      const rt = s.c.write.refUpdate.callsTo('readTree')[0];
      expect(rt?.[1]).toBe(before);
      expect(rt?.[2]).toEqual({ reset: true });
    });

    it('refuses when the index changed since the save', async () => {
      const s = await afterWrite({ stage: true });
      s.c.write.refUpdate.expectCall('writeTree').returns(ok(unsafeOid('4'.repeat(40))));
      const e = errorOf(
        await s.h.undo(
          s.ctx,
          s.p,
          snapshot(s.head, { indexCaptured: true, indexTree: unsafeOid('3'.repeat(40)) }),
          s.r,
        ),
      );
      expect(e).toMatchObject({ code: 'UndoConflict', details: { what: 'index' } });
      expect(s.c.write.refUpdate.callsTo('readTree')).toEqual([]);
    });

    it('refuses when the snapshot could not capture the index (unmerged)', async () => {
      const s = await afterWrite({ stage: true });
      const e = errorOf(await s.h.undo(s.ctx, s.p, snapshot(s.head), s.r));
      expect(e.message.key).toBe('files.undo.noIndex');
      expect(s.c.write.refUpdate.callsTo('readTree')).toEqual([]);
    });

    it('is repeatable after a partial failure (index restored, file not yet)', async () => {
      const s = await afterWrite({ stage: true });
      const before = unsafeOid('3'.repeat(40));
      const snap = snapshot(s.head, { indexCaptured: true, indexTree: before });
      // First attempt: the index is restored, the checkout of the file fails.
      s.c.write.refUpdate.expectCall('writeTree').returns(ok(s.stageTree));
      s.c.write.refUpdate.expectCall('readTree').returns(done);
      s.c.write.workingTree.expectCall('discard').returns(failure('Io'));
      expect(errorOf(await s.h.undo(s.ctx, s.p, snap, s.r)).code).toBe('Io');
      // Second attempt: the index already equals the snapshot's; the file still holds the save.
      s.c.write.refUpdate.expectCall('writeTree').returns(ok(before));
      s.c.write.refUpdate.expectCall('readTree').returns(done);
      s.c.write.workingTree.expectCall('discard').returns(done);
      valueOf(await s.h.undo(s.ctx, s.p, snap, s.r));
    });
  });

  it('passes a restore failure through', async () => {
    const { h, ctx, c, head, p, r } = await afterWrite();
    c.write.workingTree.expectCall('discard').returns(failure('GitFailed'));
    expect(errorOf(await h.undo(ctx, p, snapshot(head), r)).code).toBe('GitFailed');
  });

  it('is idempotent for a file that is already back to its earlier state', async () => {
    const { h, ctx, c, head, p, r, fs } = await afterWrite();
    await fs.writeFileAtomic('/repo/a.txt', 'old\n');
    c.write.workingTree.expectCall('discard').returns(done);
    valueOf(await h.undo(ctx, p, snapshot(head), r));
  });
});

describe('guards that only redo can reach', () => {
  it('refuses content over the cap when redo writes again', async () => {
    const s = await setup();
    const r = valueOf(await s.h.execute(s.ctx, params()));
    const small = fileWriteHandler({ fs: s.fs, maxFileBytes: 2 });
    await s.fs.writeFileAtomic('/repo/a.txt', 'old\n');
    const snap = snapshot(s.head);
    // The file is above the new cap too, so reading it back for the compare-and-swap fails first.
    expect(errorOf(await small.redo(s.ctx, params(), snap, r)).message.key).toBe('files.tooLarge');
  });

  it('refuses over-cap content on a file that does not exist yet', async () => {
    const s = await setup();
    const r = valueOf(await s.h.execute(s.ctx, params({ path: 'n.txt' })));
    await s.fs.remove('/repo/n.txt', { recursive: false });
    const small = fileWriteHandler({ fs: s.fs, maxFileBytes: 2 });
    expect(
      errorOf(await small.redo(s.ctx, params({ path: 'n.txt' }), snapshot(s.head), r)).message.key,
    ).toBe('files.tooLarge');
  });

  it('falls back to the written size when the file cannot be stat-ed after the write', async () => {
    const s = await setup();
    const original = s.fs.stat.bind(s.fs);
    let afterWrite = false;
    const write = s.fs.writeFileAtomic.bind(s.fs);
    s.fs.writeFileAtomic = async (p, d, o) => {
      const r = await write(p, d, o);
      afterWrite = true;
      return r;
    };
    s.fs.stat = (p, o) => (afterWrite ? Promise.resolve(ok(null)) : original(p, o));
    const r = valueOf(await s.h.execute(s.ctx, params()));
    expect(r.version).toEqual({ mtimeMs: 0, size: 4 });
  });
});

describe('redo', () => {
  async function undone(over: Partial<FileWriteParams> = {}) {
    const s = await setup();
    const p = params(over);
    if (p.stage) {
      s.c.write.workingTree.expectCall('stage').returns(done);
      s.c.write.refUpdate.expectCall('writeTree').returns(ok(unsafeOid('2'.repeat(40))));
    }
    const r = valueOf(await s.h.execute(s.ctx, p));
    // Put the file back to what it was, as undo would.
    if (r.before === null) await s.fs.remove('/repo/a.txt', { recursive: false });
    else await s.fs.writeFileAtomic('/repo/a.txt', 'old\n');
    return { ...s, p, r, snap: snapshot(s.head) };
  }

  it('writes the content again and keeps the original description of the save', async () => {
    const { h, ctx, p, r, snap, fs } = await undone();
    const again = valueOf(await h.redo(ctx, p, snap, r));
    expect(fs.peekText('/repo/a.txt')).toBe('new\n');
    expect(again).toMatchObject({
      created: false,
      before: r.before,
      after: r.after,
      changed: true,
    });
  });

  it('recreates a file the save created, with its directories', async () => {
    const { h, ctx, p, r, snap, fs } = await undone({ path: 'k/l.txt' });
    await fs.remove('/repo/k', { recursive: true });
    const again = valueOf(await h.redo(ctx, p, snap, r));
    expect(fs.peekText('/repo/k/l.txt')).toBe('new\n');
    expect(again).toMatchObject({ created: true, createdDirs: ['k'] });
  });

  it('does not apply the stale check of the original save', async () => {
    const { h, ctx, p, r, snap } = await undone({ expected: { mtimeMs: -1, size: 0 } });
    valueOf(await h.redo(ctx, p, snap, r));
  });

  it('refuses when the file was edited between undo and redo, and when HEAD moved', async () => {
    const { h, ctx, p, r, snap, fs, head } = await undone();
    await fs.writeFileAtomic('/repo/a.txt', 'someone else');
    expect(errorOf(await h.redo(ctx, p, snap, r))).toMatchObject({
      code: 'UndoConflict',
      details: { what: 'file' },
    });
    expect(fs.peekText('/repo/a.txt')).toBe('someone else');
    await fs.writeFileAtomic('/repo/a.txt', 'old\n');
    const moved = snapshot({ ...head, oid: unsafeOid('9'.repeat(40)) });
    expect(errorOf(await h.redo(ctx, p, moved, r)).details).toMatchObject({ what: 'head' });
  });

  it('stages again and refuses when the index changed', async () => {
    const s = await undone({ stage: true });
    const before = unsafeOid('3'.repeat(40));
    const snap = snapshot(s.head, { indexCaptured: true, indexTree: before });
    s.c.write.refUpdate.expectCall('writeTree').returns(ok(unsafeOid('7'.repeat(40))));
    expect(errorOf(await s.h.redo(s.ctx, s.p, snap, s.r)).details).toMatchObject({ what: 'index' });
    s.c.write.refUpdate.expectCall('writeTree').returns(ok(before));
    s.c.write.workingTree.expectCall('stage').returns(done);
    s.c.write.refUpdate.expectCall('writeTree').returns(ok(unsafeOid('2'.repeat(40))));
    valueOf(await s.h.redo(s.ctx, s.p, snap, s.r));
    expect(s.c.write.workingTree.callsTo('stage')).toHaveLength(2);
  });

  it('rolls back when staging fails during redo', async () => {
    const s = await undone({ stage: true });
    s.c.write.refUpdate.expectCall('writeTree').returns(ok(unsafeOid('2'.repeat(40))));
    s.c.write.workingTree.expectCall('stage').returns(failure('IndexLocked'));
    expect(errorOf(await s.h.redo(s.ctx, s.p, s.snap, s.r)).code).toBe('IndexLocked');
    expect(s.fs.peekText('/repo/a.txt')).toBe('old\n');
  });
});
