import { describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath } from '@git-averse/domain';

import {
  OID_A,
  OID_B,
  OID_C,
  fakeRewriteStack,
  unmergedRecord,
  type FakeRewriteStack,
} from './__fixtures__/fake-stack.js';
import { expandToolArgs, stageFileName } from './mergetool.js';
import type { MergeToolCommand } from './types.js';

const p = unsafeRepoRelativePath;
const enc = new TextEncoder();
const merged = '/work/my repo/src/a.b.txt';
const tool: MergeToolCommand = {
  executable: '/opt/meld',
  args: ['--base=$BASE', '${LOCAL}', '$REMOTE', '-o', '$MERGED', '$BASEMENT', '$$LOCAL'],
};

function conflicted(s: FakeRewriteStack, records?: string): void {
  s.spawner
    .on(['ls-files'])
    .stdout(
      records ??
        unmergedRecord('100644', OID_A, 1, 'src/a.b.txt') +
          unmergedRecord('100644', OID_B, 2, 'src/a.b.txt') +
          unmergedRecord('100644', OID_C, 3, 'src/a.b.txt'),
    );
  s.pool.add({ oid: OID_A, type: 'blob', body: enc.encode('base\n') });
  s.pool.add({ oid: OID_B, type: 'blob', body: enc.encode('ours\n') });
  s.pool.add({ oid: OID_C, type: 'blob', body: enc.encode('theirs\n') });
  s.fs.seed({ [merged]: '<<<<<<< conflict\n' });
}

describe('MergeToolCli.launch', () => {
  it('writes the stages, runs the tool without a shell and removes the temporary files', async () => {
    const s = fakeRewriteStack();
    conflicted(s);
    const dir = s.gitPath('git-averse/mergetool/1');
    let seen: Record<string, string | undefined> = {};
    s.toolSpawner.on((spec) => {
      seen = {
        base: s.fs.peekText(`${dir}/a.b_BASE_1.txt`),
        local: s.fs.peekText(`${dir}/a.b_LOCAL_1.txt`),
        remote: s.fs.peekText(`${dir}/a.b_REMOTE_1.txt`),
      };
      s.fs.seed({ [merged]: 'resolved\n' });
      return spec.executable === '/opt/meld';
    });
    const r = await s.engine.mergeTool.launch(s.repo, p('src/a.b.txt'), tool);
    expect(r).toEqual({ ok: true, value: { exitCode: 0, resolved: true } });
    const spec = s.toolSpawner.calls[0]?.spec;
    expect(spec?.args).toEqual([
      `--base=${dir}/a.b_BASE_1.txt`,
      `${dir}/a.b_LOCAL_1.txt`,
      `${dir}/a.b_REMOTE_1.txt`,
      '-o',
      merged,
      '$BASEMENT',
      `$${dir}/a.b_LOCAL_1.txt`,
    ]);
    expect(spec?.cwd).toBe('/work/my repo');
    expect(spec?.env).toEqual(s.installation.env);
    expect(spec?.stdin).toBe('ignore');
    expect(seen).toEqual({ base: 'base\n', local: 'ours\n', remote: 'theirs\n' });
    expect(s.fs.list().some((f) => f.path.includes('mergetool/1'))).toBe(false);
  });

  it('an unchanged file is not resolved; trustExitCode trusts the exit code', async () => {
    const s = fakeRewriteStack();
    conflicted(s);
    s.toolSpawner.on([/^--base=/]).exit(0);
    s.toolSpawner.on([/^--base=/]).exit(1);
    s.spawner
      .on(['ls-files'])
      .stdout(
        unmergedRecord('100644', OID_B, 2, 'src/a.b.txt') +
          unmergedRecord('100644', OID_C, 3, 'src/a.b.txt'),
      );
    const a = await s.engine.mergeTool.launch(s.repo, p('src/a.b.txt'), tool);
    expect(a).toEqual({ ok: true, value: { exitCode: 0, resolved: false } });
    const b = await s.engine.mergeTool.launch(s.repo, p('src/a.b.txt'), {
      ...tool,
      trustExitCode: true,
    });
    expect(b).toEqual({ ok: true, value: { exitCode: 1, resolved: false } });
  });

  it('a merged file that appears counts as resolved; one that vanishes does not', async () => {
    const s = fakeRewriteStack();
    conflicted(s);
    void s.fs.remove(merged, { recursive: false });
    s.toolSpawner.on(() => {
      s.fs.seed({ [merged]: 'new\n' });
      return true;
    });
    expect(await s.engine.mergeTool.launch(s.repo, p('src/a.b.txt'), tool)).toEqual({
      ok: true,
      value: { exitCode: 0, resolved: true },
    });
    const t = fakeRewriteStack();
    conflicted(t);
    t.toolSpawner.on(() => {
      void t.fs.remove(merged, { recursive: false });
      return true;
    });
    expect(await t.engine.mergeTool.launch(t.repo, p('src/a.b.txt'), tool)).toEqual({
      ok: true,
      value: { exitCode: 0, resolved: false },
    });
  });

  it('cancellation kills the tool tree and still cleans up', async () => {
    const s = fakeRewriteStack();
    conflicted(s);
    s.toolSpawner.on([/^--base=/]).hang();
    const ac = new AbortController();
    const pending = s.engine.mergeTool.launch(s.repo, p('src/a.b.txt'), tool, {
      signal: ac.signal,
    });
    await new Promise((r) => setTimeout(r, 10));
    ac.abort();
    const r = await pending;
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    expect(s.toolSpawner.calls[0]?.killed).toBe('tree');
    expect(s.fs.list().some((f) => f.path.includes('mergetool/1'))).toBe(false);
  });

  it('a pre-aborted signal never starts the tool', async () => {
    const s = fakeRewriteStack();
    conflicted(s);
    const ac = new AbortController();
    ac.abort();
    const r = await s.engine.mergeTool.launch(s.repo, p('src/a.b.txt'), tool, {
      signal: ac.signal,
    });
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    expect(s.toolSpawner.calls).toHaveLength(0);
  });

  it('reports a missing tool and file system failures, cleaning up', async () => {
    const s = fakeRewriteStack();
    conflicted(s);
    s.toolSpawner.on([/^--base=/]).spawnError('NotFound');
    const r = await s.engine.mergeTool.launch(s.repo, p('src/a.b.txt'), tool);
    expect(r.ok ? 'ok' : r.error.code).toBe('NotFound');
    for (const op of ['mkdirp', 'writeFileAtomic'] as const) {
      const t = fakeRewriteStack();
      conflicted(t);
      t.fs.failNext(op, 'Io');
      const r2 = await t.engine.mergeTool.launch(t.repo, p('src/a.b.txt'), tool);
      expect(r2.ok ? 'ok' : r2.error.code).toBe('Io');
      expect(t.toolSpawner.calls).toHaveLength(0);
    }
    const u = fakeRewriteStack();
    conflicted(u);
    u.toolSpawner.on(() => {
      u.fs.failNext('remove', 'Io');
      return true;
    });
    expect((await u.engine.mergeTool.launch(u.repo, p('src/a.b.txt'), tool)).ok).toBe(true);
    expect(u.logger.find('rewrite.mergeTool.cleanupFailed')).toHaveLength(1);
  });

  it('refuses unsupported conflicts, big files, bad tools, bare repositories', async () => {
    const del = fakeRewriteStack();
    conflicted(
      del,
      unmergedRecord('100644', OID_A, 1, 'src/a.b.txt') +
        unmergedRecord('100644', OID_C, 3, 'src/a.b.txt'),
    );
    const r1 = await del.engine.mergeTool.launch(del.repo, p('src/a.b.txt'), tool);
    expect(r1.ok ? 'ok' : r1.error.details).toMatchObject({
      reason: 'mergeToolUnsupported',
      kind: 'deletedByUs',
    });
    const link = fakeRewriteStack();
    conflicted(
      link,
      unmergedRecord('120000', OID_B, 2, 'src/a.b.txt') +
        unmergedRecord('120000', OID_C, 3, 'src/a.b.txt'),
    );
    const r2 = await link.engine.mergeTool.launch(link.repo, p('src/a.b.txt'), tool);
    expect(r2.ok ? 'ok' : r2.error.details['type']).toBe('symlink');

    const big = fakeRewriteStack();
    conflicted(big);
    big.pool.add({ oid: OID_B, type: 'blob', body: new Uint8Array(2048) });
    big.pool.objects.set(OID_B, { oid: OID_B, type: 'blob', body: new Uint8Array(4096) });
    const realRead = big.pool.read.bind(big.pool);
    big.pool.read = async (spec, o) => {
      const r = await realRead(spec, o);
      return r.ok && spec === OID_B ? { ok: true, value: { ...r.value, truncated: true } } : r;
    };
    const r3 = await big.engine.mergeTool.launch(big.repo, p('src/a.b.txt'), tool);
    expect(r3.ok ? 'ok' : r3.error.message.key).toBe('error.rewrite.mergeToolTooLarge');

    const missing = fakeRewriteStack();
    conflicted(missing);
    missing.pool.objects.delete(OID_C);
    expect((await missing.engine.mergeTool.launch(missing.repo, p('src/a.b.txt'), tool)).ok).toBe(
      false,
    );
    const missingBase = fakeRewriteStack();
    conflicted(missingBase);
    missingBase.pool.objects.delete(OID_A);
    expect(
      (await missingBase.engine.mergeTool.launch(missingBase.repo, p('src/a.b.txt'), tool)).ok,
    ).toBe(false);
    const missingOurs = fakeRewriteStack();
    conflicted(missingOurs);
    missingOurs.pool.objects.delete(OID_B);
    expect(
      (await missingOurs.engine.mergeTool.launch(missingOurs.repo, p('src/a.b.txt'), tool)).ok,
    ).toBe(false);

    const s = fakeRewriteStack();
    for (const bad of [
      { executable: '', args: [] },
      { executable: 'x\0', args: [] },
      { executable: 'x', args: 'a' },
      { executable: 'x', args: ['a\0'] },
      { executable: 'x', args: [3] },
      null,
    ]) {
      const r = await s.engine.mergeTool.launch(s.repo, p('f'), bad as never);
      expect(r.ok ? 'ok' : r.error.code).toBe('InvalidArgument');
    }
    const r4 = await s.engine.mergeTool.launch(s.repo, '' as never, tool);
    expect(r4.ok ? 'ok' : r4.error.code).toBe('InvalidArgument');
    const bare = fakeRewriteStack({ bare: true });
    const r5 = await bare.engine.mergeTool.launch(bare.repo, p('f'), tool);
    expect(r5.ok ? 'ok' : r5.error.code).toBe('PreconditionFailed');
    const none = fakeRewriteStack({ noSpawner: true });
    const r6 = await none.engine.mergeTool.launch(none.repo, p('f'), tool);
    expect(r6.ok ? 'ok' : r6.error.code).toBe('Unsupported');
    const listing = fakeRewriteStack();
    listing.spawner.on(['ls-files']).stderr('fatal: x\n').exit(128);
    expect((await listing.engine.mergeTool.launch(listing.repo, p('f'), tool)).ok).toBe(false);
  });
});

describe('helpers', () => {
  it('stageFileName keeps the extension and handles dotfiles and plain names', () => {
    expect(stageFileName('dir/name.tar.gz', 'BASE', 3)).toBe('name.tar_BASE_3.gz');
    expect(stageFileName('.gitignore', 'LOCAL', 1)).toBe('.gitignore_LOCAL_1');
    expect(stageFileName('Makefile', 'REMOTE', 2)).toBe('Makefile_REMOTE_2');
  });

  it('expandToolArgs replaces only whole placeholder names', () => {
    const files = { BASE: '/b', LOCAL: '/l', REMOTE: '/r', MERGED: '/m' };
    expect(
      expandToolArgs(['$BASE', '${MERGED}', 'x$REMOTE_y', '$LOCALE', '$REMOTE.txt', '$'], files),
    ).toEqual(['/b', '/m', 'x$REMOTE_y', '$LOCALE', '/r.txt', '$']);
  });
});
