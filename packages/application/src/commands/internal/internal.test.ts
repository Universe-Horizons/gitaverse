import * as fc from 'fast-check';
import { afterEach, describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRefName,
  unsafeRepoId,
  unsafeRepoPath,
  type RepositoryInfo,
} from '@git-averse/domain';
import { ok } from '@git-averse/kernel';
import type { GitEngine } from '@git-averse/ports';
import { arb } from '@git-averse/testing/arb';

import { probeHandler } from '../__fixtures__/handlers.js';
import { makeHarness, type Harness } from '../__fixtures__/harness.js';
import { undoGuarantees } from '../guarantees.js';
import { CommandRegistry } from '../registry.js';
import { commandKinds } from '../types.js';

import { normalizeForIdentity, worktreeKey } from './identity.js';
import { decodeRefs, encodeRefs } from './refs-blob.js';
import { readRefs, transition } from './state.js';
import { commandEngine, stableHash } from './support.js';

let h: Harness | undefined;
afterEach(async () => {
  await h?.dispose();
  h = undefined;
});

const oid = (c: string) => unsafeOid(c.repeat(40));

describe('refs blob', () => {
  it('encodes sorted lines and decodes them back', () => {
    const text = encodeRefs({
      mode: 'list',
      refs: { 'refs/tags/v1': oid('b'), 'refs/heads/a': oid('a'), 'refs/heads/gone': null },
    });
    expect(text).toBe(
      `# git-averse refs v1 list\n${'a'.repeat(40)} refs/heads/a\n- refs/heads/gone\n${'b'.repeat(40)} refs/tags/v1\n`,
    );
    expect(decodeRefs(text)).toEqual({
      ok: true,
      value: {
        mode: 'list',
        refs: { 'refs/heads/a': oid('a'), 'refs/heads/gone': null, 'refs/tags/v1': oid('b') },
      },
    });
    expect(decodeRefs('# git-averse refs v1 all')).toEqual({
      ok: true,
      value: { mode: 'all', refs: {} },
    });
  });

  it('rejects a bad header or bad lines', () => {
    for (const bad of [
      '',
      'refs\n',
      '# git-averse refs v2 all\n',
      '# git-averse refs v1 all\nnospace\n',
      '# git-averse refs v1 all\nzz refs/heads/a\n',
      `# git-averse refs v1 all\n${'a'.repeat(40)} bad..ref\n`,
      '# git-averse refs v1 all\n refs/heads/a\n',
    ]) {
      const r = decodeRefs(bad);
      expect(r.ok, bad).toBe(false);
      expect(r.ok ? undefined : r.error.code).toBe('ParseError');
    }
  });

  it('round-trips any set of refs (property)', () => {
    fc.assert(
      fc.property(
        fc.constantFrom('all' as const, 'list' as const),
        fc.dictionary(arb.refName, fc.option(arb.oid('sha1'), { nil: null }), { maxKeys: 30 }),
        (mode, refs) => {
          const decoded = decodeRefs(encodeRefs({ mode, refs }));
          expect(decoded).toEqual({ ok: true, value: { mode, refs } });
        },
      ),
    );
  });
});

describe('stableHash', () => {
  it('is deterministic, 16 hex digits, and separates near inputs', () => {
    expect(stableHash('/a/b')).toBe(stableHash('/a/b'));
    expect(stableHash('/a/b')).toMatch(/^[0-9a-f]{16}$/);
    expect(stableHash('')).toMatch(/^[0-9a-f]{16}$/);
    const seen = new Set<string>();
    for (let i = 0; i < 2000; i++) seen.add(stableHash(`/repo/${String(i)}`));
    expect(seen.size).toBe(2000);
    expect(stableHash('ü 😀')).not.toBe(stableHash('u 😀'));
  });
});

describe('identity helpers', () => {
  const info = (gitDir: string, commonDir: string): RepositoryInfo => ({
    id: unsafeRepoId('x'),
    worktree: unsafeRepoPath('/w'),
    gitDir: unsafeRepoPath(gitDir),
    commonDir: unsafeRepoPath(commonDir),
    isBare: false,
    isShallow: false,
    objectFormat: 'sha1',
  });

  it('normalises separators, trailing slashes and Windows case', () => {
    expect(normalizeForIdentity('/home/u/repo/.git/')).toBe('/home/u/repo/.git');
    expect(normalizeForIdentity('C:\\Users\\Me\\Repo\\.git')).toBe('c:/users/me/repo/.git');
    expect(normalizeForIdentity('\\\\Server\\Share\\Repo')).toBe('//server/share/repo');
    expect(normalizeForIdentity('/Case/Sensitive')).toBe('/Case/Sensitive');
  });

  it("keys the main worktree 'main' and linked ones by their admin directory", () => {
    expect(worktreeKey(info('/r/.git', '/r/.git'))).toBe('main');
    expect(worktreeKey(info('C:\\r\\.git', 'c:/r/.git/'))).toBe('main');
    const linked = worktreeKey(info('/r/.git/worktrees/feature x', '/r/.git'));
    expect(linked).toMatch(/^wt-feature_x-[0-9a-f]{8}$/);
    expect(worktreeKey(info('/r/.git/worktrees/..hidden', '/r/.git'))).toMatch(/^wt-_hidden-/);
    expect(worktreeKey(info('C:\\r\\.git\\worktrees\\WT', 'C:\\r\\.git'))).toMatch(/^wt-wt-/);
    expect(linked).not.toBe(worktreeKey(info('/r/.git/worktrees/feature_x', '/r/.git')));
  });
});

describe('CommandRegistry', () => {
  it('registers, lists sorted descriptors and releases idempotently', () => {
    const reg = new CommandRegistry();
    const a = reg.register(probeHandler({ type: 'tag.create' }));
    reg.register(
      probeHandler({ type: 'branch.create', cancellable: 'cooperative', undoable: false }),
    );
    expect(reg.list()).toEqual([
      { type: 'branch.create', kind: 'local', undoable: false, cancellable: 'cooperative' },
      { type: 'tag.create', kind: 'local', undoable: true, cancellable: 'queued-only' },
    ]);
    expect(reg.get('tag.create')?.type).toBe('tag.create');
    expect(reg.get('nope')).toBeUndefined();
    expect(() => reg.register(probeHandler({ type: 'tag.create' }))).toThrow(/already registered/);
    a.release();
    a.release();
    expect(reg.get('tag.create')).toBeUndefined();
    const b = reg.register(probeHandler({ type: 'tag.create' }));
    a.release();
    expect(reg.get('tag.create')).toBeDefined();
    b.release();
    expect(reg.list().map((d) => d.type)).toEqual(['branch.create']);
  });
});

describe('undoGuarantees', () => {
  it('has one row per command kind with the plan columns', () => {
    expect(Object.keys(undoGuarantees).sort()).toEqual([...commandKinds].sort());
    for (const k of commandKinds) {
      expect(undoGuarantees[k]).toMatchObject({ refs: true, head: true, index: 'ifMergeable' });
    }
    expect(undoGuarantees.discard.worktree).toBe('backupOnly');
    expect(undoGuarantees.reset.worktree).toBe('backupOnly');
    expect(undoGuarantees['stash.pop'].worktree).toBe('backupOnly');
    expect(undoGuarantees.commit.worktree).toBe('none');
    expect(undoGuarantees['branch.create'].worktree).toBe('none');
    expect(Object.isFrozen(undoGuarantees)).toBe(true);
  });
});

describe('commandEngine', () => {
  it('keeps real ports and fills missing write ports with Unsupported', async () => {
    h = await makeHarness({ samples: false });
    const engine = commandEngine(h.session.engine);
    expect(engine.refUpdate).toBe(h.session.engine.refUpdate);
    const r = await engine.submodule.list(h.session.info);
    expect(r.ok ? undefined : r.error).toMatchObject({
      code: 'Unsupported',
      details: { port: 'submodule', method: 'list' },
    });
    // Not thenable, and symbol keys are absent.
    expect((engine.hooks as unknown as { then?: unknown }).then).toBeUndefined();
    expect((engine.hooks as unknown as Record<symbol, unknown>)[Symbol.iterator]).toBeUndefined();
    const bare: GitEngine = { ...h.session.engine };
    delete (bare as { refUpdate?: unknown }).refUpdate;
    const e2 = commandEngine(bare);
    expect((await e2.refUpdate.writeTree(h.session.info)).ok).toBe(false);
  });
});

describe('readRefs', () => {
  it('never records our own refs, even when a port lists them', async () => {
    h = await makeHarness({ samples: false });
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    const ctx = h.context();
    const list = ctx.engine.refs.list.bind(ctx.engine.refs);
    const leaky = {
      ...ctx,
      engine: {
        ...ctx.engine,
        refs: {
          ...ctx.engine.refs,
          list: async (...a: Parameters<typeof list>) => {
            const r = await list(...a);
            if (!r.ok) return r;
            return ok([
              ...r.value,
              {
                name: unsafeRefName('refs/git-averse/undo'),
                oid: oid('a'),
                objectType: 'commit' as const,
                isHead: false,
              },
            ]);
          },
        },
      },
    };
    const all = await readRefs(leaky, 'all');
    expect(all.ok ? Object.keys(all.value) : undefined).toEqual(['refs/heads/main']);
    expect(await readRefs(leaky, [])).toEqual({ ok: true, value: {} });
  });
});

describe('transition', () => {
  async function setup(): Promise<Harness> {
    h = await makeHarness({ samples: false });
    h.fake.commitFiles({ 'a.txt': 'a\n' });
    return h;
  }

  it('moves HEAD before the refs, so a refused detaching checkout changes nothing', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const c1 = harness.fake.headOid() ?? oid('0');
    harness.fake.refs.set('refs/heads/x', c1);
    harness.fake.failNext('branch.checkout', 'WouldOverwrite');
    const r = await transition(
      ctx,
      { head: { kind: 'branch', ref: 'refs/heads/main', oid: c1 }, refs: { 'refs/heads/x': c1 } },
      { head: { kind: 'detached', oid: c1 }, refs: { 'refs/heads/x': null } },
      { index: false, reason: 'r' },
    );
    expect(r.ok ? undefined : r.error.code).toBe('UndoConflict');
    expect(harness.fake.refs.get('refs/heads/x')).toBe(c1);
    expect(harness.fake.head).toEqual({ kind: 'branch', ref: 'refs/heads/main' });
    expect(harness.fake.calls.filter((c) => c === 'refUpdate.delete')).toEqual([]);
  });

  it('moves HEAD between branch, detached and unborn states', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const c1 = harness.fake.headOid() ?? oid('0');
    const c2 = harness.fake.commitFiles({ 'b.txt': 'b\n' });
    const onMain = { head: { kind: 'branch' as const, ref: 'refs/heads/main', oid: c2 }, refs: {} };
    const detached1 = { head: { kind: 'detached' as const, oid: c1 }, refs: {} };
    const detached2 = { head: { kind: 'detached' as const, oid: c2 }, refs: {} };
    // Symbolic → detached: a detaching checkout.
    expect((await transition(ctx, onMain, detached1, { index: false, reason: 'r' })).ok).toBe(true);
    expect(harness.fake.head).toEqual({ kind: 'detached', oid: c1 });
    expect(harness.fake.calls).toContain('branch.checkout');
    // Detached → detached: update-ref HEAD.
    expect((await transition(ctx, detached1, detached2, { index: false, reason: 'r' })).ok).toBe(
      true,
    );
    expect(harness.fake.head).toEqual({ kind: 'detached', oid: c2 });
    // Detached → branch (also unborn): symbolic-ref.
    const unborn = { head: { kind: 'unborn' as const, ref: 'refs/heads/orphan' }, refs: {} };
    expect((await transition(ctx, detached2, unborn, { index: false, reason: 'r' })).ok).toBe(true);
    expect(harness.fake.head).toEqual({ kind: 'branch', ref: 'refs/heads/orphan' });
    // HEAD elsewhere than expected → UndoConflict.
    const r = await transition(ctx, detached1, onMain, { index: false, reason: 'r' });
    expect(r.ok ? undefined : r.error).toMatchObject({
      code: 'UndoConflict',
      details: { what: 'head' },
    });
  });

  it('reports incomplete recorded heads and racing HEAD updates', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const c1 = harness.fake.headOid() ?? oid('0');
    const main = { head: { kind: 'branch' as const, ref: 'refs/heads/main', oid: c1 }, refs: {} };
    const noRef = await transition(
      ctx,
      main,
      { head: { kind: 'branch' }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(noRef.ok ? undefined : noRef.error.code).toBe('PreconditionFailed');
    const noOid = await transition(
      ctx,
      main,
      { head: { kind: 'detached' }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(noOid.ok ? undefined : noOid.error.code).toBe('PreconditionFailed');
    const badRef = await transition(
      ctx,
      main,
      { head: { kind: 'branch', ref: 'bad ref' }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(badRef.ok).toBe(false);
    const badOid = await transition(
      ctx,
      main,
      { head: { kind: 'detached', oid: 'zz' }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(badOid.ok).toBe(false);
    harness.fake.failNext('branch.checkout', 'WouldOverwrite');
    const blocked = await transition(
      ctx,
      main,
      { head: { kind: 'detached', oid: c1 }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(blocked.ok ? undefined : blocked.error.code).toBe('UndoConflict');
    harness.fake.failNext('branch.checkout', 'Io');
    const io = await transition(
      ctx,
      main,
      { head: { kind: 'detached', oid: c1 }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(io.ok ? undefined : io.error.code).toBe('Io');
    harness.fake.head = { kind: 'detached', oid: c1 };
    const det = { head: { kind: 'detached' as const, oid: c1 }, refs: {} };
    harness.fake.failNext('refUpdate.update', 'PreconditionFailed');
    const race = await transition(
      ctx,
      det,
      { head: { kind: 'detached', oid: oid('e') }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(race.ok ? undefined : race.error.code).toBe('UndoConflict');
    harness.fake.failNext('refUpdate.update', 'Io');
    const raceIo = await transition(
      ctx,
      det,
      { head: { kind: 'detached', oid: oid('e') }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(raceIo.ok ? undefined : raceIo.error.code).toBe('Io');
    harness.fake.failNext('discovery.head', 'Io');
    const headIo = await transition(ctx, det, main, { index: false, reason: 'r' });
    expect(headIo.ok ? undefined : headIo.error.code).toBe('Io');
    const badCurrent = await transition(
      ctx,
      { head: { kind: 'detached', oid: 'zz' }, refs: {} },
      { head: { kind: 'detached', oid: c1 }, refs: {} },
      { index: false, reason: 'r' },
    );
    expect(badCurrent.ok).toBe(false);
  });

  it('validates recorded refs and index trees, and restores worktree paths', async () => {
    const harness = await setup();
    const ctx = harness.context();
    const head = { kind: 'branch' as const, ref: 'refs/heads/main' };
    const badName = await transition(
      ctx,
      { head, refs: { 'bad ref': null } },
      { head, refs: { 'bad ref': oid('a') } },
      { index: false, reason: 'r' },
    );
    expect(badName.ok).toBe(false);
    const c1 = harness.fake.headOid() ?? oid('0');
    harness.fake.refs.set('refs/heads/x', c1);
    const badOld = await transition(
      ctx,
      { head, refs: { 'refs/heads/x': 'zz' } },
      { head, refs: { 'refs/heads/x': c1 } },
      { index: false, reason: 'r' },
    );
    expect(badOld.ok).toBe(false);
    const badNew = await transition(
      ctx,
      { head, refs: { 'refs/heads/x': c1 } },
      { head, refs: { 'refs/heads/x': 'zz' } },
      { index: false, reason: 'r' },
    );
    expect(badNew.ok).toBe(false);
    harness.fake.failNext('refs.list', 'Io');
    const listIo = await transition(
      ctx,
      { head, refs: { 'refs/heads/x': c1 } },
      { head, refs: { 'refs/heads/x': null } },
      { index: false, reason: 'r' },
    );
    expect(listIo.ok ? undefined : listIo.error.code).toBe('Io');
    const tree = await ctx.engine.refUpdate.writeTree(ctx.session.info);
    if (!tree.ok) throw new Error('tree');
    const badTree = await transition(
      ctx,
      { head, refs: {}, indexTree: tree.value },
      { head, refs: {}, indexTree: 'zz' },
      { index: true, reason: 'r' },
    );
    expect(badTree.ok).toBe(false);
    harness.fake.failNext('refUpdate.readTree', 'Io');
    const readIo = await transition(
      ctx,
      { head, refs: {}, indexTree: tree.value },
      { head, refs: {}, indexTree: oid('c') },
      { index: true, reason: 'r' },
    );
    expect(readIo.ok ? undefined : readIo.error.code).toBe('Io');
    // Worktree restore from a commit.
    harness.fake.fs.seed({ '/repo/a.txt': 'changed\n' });
    const restored = await transition(
      ctx,
      { head, refs: {} },
      { head, refs: {} },
      { index: false, reason: 'r', worktreeFrom: { commit: c1, paths: ['a.txt'] } },
    );
    expect(restored.ok).toBe(true);
    expect(new TextDecoder().decode(harness.fake.fs.peek('/repo/a.txt'))).toBe('a\n');
    const none = await transition(
      ctx,
      { head, refs: {} },
      { head, refs: {} },
      { index: false, reason: 'r', worktreeFrom: { commit: c1, paths: [] } },
    );
    expect(none.ok).toBe(true);
    harness.fake.failNext('workingTree.restore', 'Io');
    const restoreIo = await transition(
      ctx,
      { head, refs: {} },
      { head, refs: {} },
      { index: false, reason: 'r', worktreeFrom: { commit: c1, paths: ['a.txt'] } },
    );
    expect(restoreIo.ok ? undefined : restoreIo.error.code).toBe('Io');
  });
});
