import { afterEach, describe, expect, it, vi } from 'vitest';
import { z } from 'zod';

import { journalFixtures } from '@git-averse/application-testing';
import type { ObservableState } from '@git-averse/git-fixtures';
import { AppError, err, ok } from '@git-averse/kernel';
import { InMemoryDocumentStore } from '@git-averse/testing';

import { fakeGitDir, fakeRoot, text } from './__fixtures__/fake-git.js';
import { probeHandler } from './__fixtures__/handlers.js';
import { makeHarness, type Harness } from './__fixtures__/harness.js';
import { derivedIdentity } from './internal/identity.js';
import { UndoJournal } from './journal.js';
import { undoRefName } from './snapshot-store.js';
import type { CommandResult, JournalEntry } from './types.js';

let h: Harness | undefined;
afterEach(async () => {
  await h?.dispose();
  h = undefined;
});

/** Observable state without our own undo chain ref. */
function state(harness: Harness): ObservableState {
  const s = harness.fake.observable();
  const refs = Object.fromEntries(Object.entries(s.refs).filter(([name]) => name !== undoRefName));
  return { ...s, refs };
}

async function setup(opts: Parameters<typeof makeHarness>[0] = {}): Promise<Harness> {
  h = await makeHarness(opts);
  h.fake.commitFiles({ 'a.txt': 'a\n', 'src/b.txt': 'b\n' });
  return h;
}

async function run(harness: Harness, type: string, params: unknown) {
  const r = await harness.runner.run({ type, params });
  if (!r.ok) throw new Error(`${type} failed: ${r.error.code} ${r.error.message.fallback}`);
  // The runner is structural; the executor behind it returns a CommandResult.
  return r.value as CommandResult;
}

function code(r: { ok: boolean; error?: { code: string } }): string | undefined {
  return r.ok ? undefined : r.error?.code;
}

async function journalName(harness: Harness): Promise<string> {
  const id = await harness.journal.repoIdentity(harness.session);
  if (!id.ok) throw new Error('identity');
  return `undo-journal/${id.value}/main/0.jsonl`;
}

describe('UndoJournal append and entries', () => {
  it('records undoable commands in order, durably, per worktree', async () => {
    const harness = await setup();
    expect(harness.journal.entries(harness.session)).toEqual([]);
    await run(harness, 'branch.create', { name: 'feature' });
    await run(harness, 'commit', { message: 'second', files: { 'c.txt': 'c\n' } });
    const entries = harness.journal.entries(harness.session);
    expect(entries.map((e) => [e.type, e.status])).toEqual([
      ['branch.create', 'done'],
      ['commit', 'done'],
    ]);
    expect(entries[0]).toMatchObject({
      params: { name: 'feature' },
      touches: ['refs'],
      description: { fallback: 'branch.create feature' },
      after: {
        refs: {
          'refs/heads/feature':
            harness.fake.refs.get('refs/heads/main') === undefined
              ? null
              : (expect.any(String) as unknown),
        },
      },
    });
    const lines = await harness.store.readLines(await journalName(harness));
    expect(
      lines.ok ? lines.value.map((l) => (JSON.parse(l) as { kind: string }).kind) : undefined,
    ).toEqual(['header', 'entry', 'entry']);
    expect(harness.events.filter(([k]) => k === 'journal.changed')).toHaveLength(2);
  });

  it('refuses entries that are not done', async () => {
    const harness = await setup();
    const e: JournalEntry = {
      id: 'x',
      at: 1,
      type: 'commit',
      params: {},
      description: { key: 'k', fallback: 'f' },
      touches: [],
      snapshot: null,
      result: null,
      after: null,
      status: 'undone',
    };
    const r = await harness.journal.append(harness.session, e);
    expect(code(r)).toBe('InvalidArgument');
  });

  it('survives a restart: a second instance over the same store sees and undoes entries', async () => {
    const harness = await setup();
    const before = state(harness);
    await run(harness, 'commit', { message: 'x', files: { 'z.txt': 'z\n' } });
    const second = new UndoJournal(harness.store, harness.clock, harness.fake.fs);
    const loaded = await second.load(harness.session);
    expect(loaded.ok ? loaded.value.map((e) => e.type) : undefined).toEqual(['commit']);
    const undone = await second.undo(harness.session, harness.executor);
    expect(undone.ok).toBe(true);
    expect(state(harness).refs).toEqual(before.refs);
    expect(state(harness).index).toEqual(before.index);
    // The first instance re-reads before acting: nothing is left to undo.
    expect(code(await harness.journal.undo(harness.session, harness.executor))).toBe('NotFound');
  });

  it('keeps a separate journal per worktree', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    const linked = await makeHarness({ store: harness.store });
    try {
      // Same store, another worktree of the same repository.
      const other = new UndoJournal(harness.store, harness.clock, harness.fake.fs);
      const info = { ...harness.session.info, gitDir: `${fakeGitDir}/worktrees/wt-1` };
      const session = Object.assign(Object.create(harness.session) as object, {
        info,
        id: 'other',
      }) as typeof harness.session;
      const loaded = await other.load(session);
      expect(loaded).toEqual({ ok: true, value: [] });
    } finally {
      await linked.dispose();
    }
  });

  it('keeps worktrees apart on one journal even when their sessions share an id', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    expect(harness.journal.entries(harness.session)).toHaveLength(1);
    // Linked worktrees share the repository id; a freed id is reused by the next worktree.
    const info = { ...harness.session.info, gitDir: `${fakeGitDir}/worktrees/wt-1` };
    const session = Object.assign(Object.create(harness.session) as object, {
      info,
      id: harness.session.id,
    }) as typeof harness.session;
    expect(harness.journal.entries(session)).toEqual([]);
    expect(await harness.journal.load(session)).toEqual({ ok: true, value: [] });
    expect(harness.journal.entries(harness.session)).toHaveLength(1);
  });

  it('refuses to touch a journal written by a newer version, and an unreadable head', async () => {
    const harness = await setup();
    const name = await journalName(harness);
    await harness.store.appendLine(name, JSON.stringify({ v: 9, kind: 'header' }));
    expect(code(await harness.journal.load(harness.session))).toBe('ParseError');
    const r = await harness.runner.run({ type: 'branch.create', params: { name: 'x' } });
    expect(r.ok && r.value).toMatchObject({
      warnings: [expect.objectContaining({ code: 'undo.unavailable' })],
    });
    const fresh = await makeHarness();
    try {
      const id = await fresh.journal.repoIdentity(fresh.session);
      if (!id.ok) throw new Error('identity');
      await fresh.store.write(`undo-journal/${id.value}/main/head`, { v: 1, segment: 'x' }, null);
      expect(code(await fresh.journal.load(fresh.session))).toBe('ParseError');
      fresh.store.failNext('read', 'Io');
      expect(code(await fresh.journal.load(fresh.session))).toBe('Io');
      await fresh.store.write(`undo-journal/${id.value}/main/head`, { v: 1, segment: 0 }, 1);
      expect(await fresh.journal.load(fresh.session)).toEqual({ ok: true, value: [] });
      fresh.store.failNext('readLines', 'Io');
      expect(code(await fresh.journal.load(fresh.session))).toBe('Io');
    } finally {
      await fresh.dispose();
    }
  });

  it('logs dropped corrupt lines and keeps the valid ones', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    await harness.store.appendLine(await journalName(harness), '{corrupt');
    await run(harness, 'branch.create', { name: 'other' });
    expect(harness.journal.entries(harness.session).map((e) => e.params)).toEqual([
      { name: 'feature' },
      { name: 'other' },
    ]);
    expect(harness.session.logger.find('undo journal lines dropped').length).toBeGreaterThan(0);
  });

  it('forgets cached entries', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    expect(harness.journal.entries(harness.session)).toHaveLength(1);
    harness.journal.forget(harness.session);
    expect(harness.journal.entries(harness.session)).toEqual([]);
  });
});

describe('UndoJournal.repoIdentity', () => {
  it('uses realpath(commonDir) and writes .git/git-averse/id only on the first write', async () => {
    const harness = await setup();
    const idFile = `${fakeGitDir}/git-averse/id`;
    const derived = await derivedIdentity(harness.fake.fs, harness.session.info);
    const id = await harness.journal.repoIdentity(harness.session);
    expect(id).toEqual(derived);
    expect(id.ok && id.value).toMatch(/^r-[0-9a-f]{16}$/);
    await harness.journal.load(harness.session);
    expect(harness.fake.fs.peek(idFile)).toBeUndefined();
    await run(harness, 'branch.create', { name: 'feature' });
    expect(text(harness.fake.fs.peek(idFile))).toBe(`${id.ok ? id.value : ''}\n`);
    expect(await harness.journal.repoIdentity(harness.session)).toEqual(id);
    // A second write keeps the pinned id.
    await run(harness, 'branch.create', { name: 'other' });
    expect(text(harness.fake.fs.peek(idFile))).toBe(`${id.ok ? id.value : ''}\n`);
  });

  it('prefers a valid pinned id (the repository moved) and ignores an invalid one', async () => {
    const harness = await setup();
    const idFile = `${fakeGitDir}/git-averse/id`;
    harness.fake.fs.seed({ [idFile]: 'pinned-id_1.0\n' });
    expect(await harness.journal.repoIdentity(harness.session)).toEqual({
      ok: true,
      value: 'pinned-id_1.0',
    });
    const derived = await derivedIdentity(harness.fake.fs, harness.session.info);
    // Not a single document-name segment: ignored like any other invalid id.
    for (const bad of ['not valid!', '.', '..', '...', '']) {
      harness.fake.fs.seed({ [idFile]: `${bad}\n` });
      expect(await harness.journal.repoIdentity(harness.session), bad).toEqual(derived);
    }
    harness.fake.fs.seed({ [idFile]: 'not valid!\n' });
    // An invalid file is replaced on the next write.
    await run(harness, 'branch.create', { name: 'feature' });
    expect(text(harness.fake.fs.peek(idFile))).toBe(`${derived.ok ? derived.value : ''}\n`);
  });

  it('falls back to the recorded path when realpath fails, and propagates cancellation', async () => {
    const harness = await setup();
    harness.fake.fs.failNext('realpath', 'NotFound');
    const r = await harness.journal.repoIdentity(harness.session);
    const again = await harness.journal.repoIdentity(harness.session);
    expect(r).toEqual(again);
    harness.fake.fs.failNext('readText', 'Cancelled');
    expect(code(await harness.journal.repoIdentity(harness.session))).toBe('Cancelled');
    harness.fake.fs.failNext('realpath', 'Cancelled');
    expect(code(await harness.journal.repoIdentity(harness.session))).toBe('Cancelled');
  });

  it('still appends when the id cannot be pinned', async () => {
    const harness = await setup();
    harness.fake.fs.failNext('mkdirp', 'Io');
    await run(harness, 'branch.create', { name: 'feature' });
    expect(harness.journal.entries(harness.session)).toHaveLength(1);
    expect(harness.session.logger.find('could not pin repository identity')).toHaveLength(1);
    harness.fake.fs.failNext('readText', 'Io');
    // readIdentity treats an unreadable id file as absent; pinning then fails with Io.
    await run(harness, 'branch.create', { name: 'other' });
    expect(harness.journal.entries(harness.session)).toHaveLength(2);
  });
});

describe('UndoJournal migrations', () => {
  it('loads schema-1 journals; their entries cannot be undone', async () => {
    const harness = await setup();
    const name = await journalName(harness);
    for (const line of journalFixtures['undo-redo'] ?? [])
      await harness.store.appendLine(name, line);
    const loaded = await harness.journal.load(harness.session);
    expect(loaded.ok ? loaded.value.map((e) => [e.id, e.status, e.after]) : undefined).toEqual([
      ['op-1', 'done', null],
      ['op-2', 'done', null],
    ]);
    const r = await harness.journal.undo(harness.session, harness.executor);
    expect(r.ok ? undefined : r.error).toMatchObject({
      code: 'PreconditionFailed',
      details: { entry: 'op-2' },
    });
    // New entries are appended in schema 2 after the old lines.
    await run(harness, 'branch.create', { name: 'feature' });
    const u = await harness.journal.undo(harness.session, harness.executor);
    expect(u.ok).toBe(true);
    expect(harness.fake.refs.has('refs/heads/feature')).toBe(false);
  });
});

describe('UndoJournal undo and redo', () => {
  it('undoes and redoes a commit (refs and index), and the stack order', async () => {
    const harness = await setup();
    const s0 = state(harness);
    await run(harness, 'commit', { message: 'one', files: { 'c.txt': 'c\n' } });
    const s1 = state(harness);
    await run(harness, 'branch.create', { name: 'feature' });
    const s2 = state(harness);
    const u1 = await harness.runner.undo();
    expect(u1.ok).toBe(true);
    expect(u1.ok && (u1.value as { value: JournalEntry }).value).toMatchObject({
      type: 'branch.create',
      status: 'undone',
    });
    expect(state(harness).refs).toEqual(s1.refs);
    const u2 = await harness.runner.undo();
    expect(u2.ok).toBe(true);
    expect(state(harness).refs).toEqual(s0.refs);
    expect(state(harness).index).toEqual(s0.index);
    expect(code(await harness.runner.undo())).toBe('NotFound');
    expect((await harness.runner.redo()).ok).toBe(true);
    expect(state(harness).refs).toEqual(s1.refs);
    expect(state(harness).index).toEqual(s1.index);
    expect((await harness.runner.redo()).ok).toBe(true);
    expect(state(harness).refs).toEqual(s2.refs);
    expect(code(await harness.runner.redo())).toBe('NotFound');
    const types = harness.events
      .filter(([k]) => k === 'op.started')
      .map(([, e]) => (e as { type: string }).type);
    expect(types).toEqual(['commit', 'branch.create', 'undo', 'undo', 'redo', 'redo']);
  });

  it('a new command after an undo drops the redo branch', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'one' });
    await harness.runner.undo();
    await run(harness, 'branch.create', { name: 'two' });
    expect(code(await harness.runner.redo())).toBe('NotFound');
    expect(harness.journal.entries(harness.session).map((e) => e.params)).toEqual([
      { name: 'two' },
    ]);
  });

  it('refuses undo and redo during an operation in progress or with a stale index.lock', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    harness.fake.opState = { kind: 'rebase', interactive: false };
    expect(code(await harness.runner.undo())).toBe('OperationInProgress');
    harness.fake.opState = { kind: 'none' };
    harness.fake.fs.seed({ [`${fakeGitDir}/index.lock`]: '' });
    expect(code(await harness.runner.undo())).toBe('IndexLocked');
    expect(harness.fake.refs.has('refs/heads/feature')).toBe(true);
    await harness.fake.fs.remove(`${fakeGitDir}/index.lock`, { recursive: false });
    expect((await harness.runner.undo()).ok).toBe(true);
    harness.fake.opState = { kind: 'merge', heads: [] };
    expect(code(await harness.runner.redo())).toBe('OperationInProgress');
    expect(harness.journal.entries(harness.session).map((e) => e.status)).toEqual(['undone']);
    // Steps also go through the lock's write events.
    expect(harness.events.filter(([k]) => k === 'op.finished')).toHaveLength(5);
  });

  it('refuses with UndoConflict when a ref no longer has its post-command value', async () => {
    const harness = await setup();
    await run(harness, 'commit', { message: 'one', files: { 'c.txt': 'c\n' } });
    const other = harness.fake.commitFiles({ 'ext.txt': 'external\n' }, 'external');
    const before = state(harness);
    const r = await harness.runner.undo();
    expect(r.ok ? undefined : r.error).toMatchObject({
      code: 'UndoConflict',
      details: { what: 'ref', ref: 'refs/heads/main', actual: other },
    });
    expect(state(harness)).toEqual(before);
    expect(harness.journal.entries(harness.session).map((e) => e.status)).toEqual(['done']);
  });

  it('refuses a redo when the repository changed after the undo', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    await harness.runner.undo();
    const head = harness.fake.headOid();
    if (head === undefined) throw new Error('head');
    harness.fake.refs.set('refs/heads/feature', head);
    const r = await harness.runner.redo();
    expect(code(r)).toBe('UndoConflict');
  });

  it('refuses when the ref update itself loses a race, and when the index changed', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    harness.fake.failNext('refUpdate.delete', 'PreconditionFailed');
    expect(code(await harness.runner.undo())).toBe('UndoConflict');
    harness.fake.failNext('refUpdate.delete', 'Io');
    expect(code(await harness.runner.undo())).toBe('Io');
    await run(harness, 'stage', { files: { 'a.txt': 'staged\n' } });
    await run(harness, 'stage', { files: { 'a.txt': 'staged again\n' } });
    harness.fake.fs.seed({ [`${fakeRoot}/x.txt`]: 'x\n' });
    // Stage x.txt behind the journal's back.
    await harness.fake.engine.workingTree?.stage(harness.session.info, [{ path: 'x.txt' }]);
    expect(code(await harness.runner.undo())).toBe('UndoConflict');
    harness.fake.unmerged = true;
    expect(code(await harness.runner.undo())).toBe('UndoConflict');
    harness.fake.unmerged = false;
    harness.fake.failNext('refUpdate.writeTree', 'Cancelled');
    expect(code(await harness.runner.undo())).toBe('Cancelled');
  });

  it("restores every ref of an 'all' snapshot that the command changed", async () => {
    const harness = await setup();
    const first = harness.fake.headOid();
    harness.fake.commitFiles({ 'n.txt': 'n\n' });
    if (first === undefined) throw new Error('head');
    harness.fake.refs.set('refs/tags/v1', first);
    harness.fake.refs.set('refs/tags/unrelated', first);
    const before = state(harness);
    await run(harness, 'tag.move', { name: 'v1' });
    await run(harness, 'tag.move', { name: 'v2', to: first });
    expect(state(harness).refs['refs/tags/v2']).toBe(first);
    // An unrelated ref changing in between does not block the undo.
    harness.fake.refs.set('refs/tags/unrelated', harness.fake.headOid() ?? first);
    expect((await harness.runner.undo()).ok).toBe(true);
    expect((await harness.runner.undo()).ok).toBe(true);
    const after = state(harness);
    expect(after.refs['refs/tags/v1']).toBe(before.refs['refs/tags/v1']);
    expect(after.refs['refs/tags/v2']).toBeUndefined();
    expect(after.refs['refs/tags/unrelated']).toBe(harness.fake.headOid());
  });

  it('restores discarded worktree files from the backup, and redo discards them again', async () => {
    const harness = await setup();
    harness.fake.fs.seed({
      [`${fakeRoot}/a.txt`]: 'precious edit\r\n',
      [`${fakeRoot}/untracked ü.txt`]: 'new file\n',
    });
    const dirty = state(harness);
    const r = await run(harness, 'discard', { paths: ['a.txt', 'untracked ü.txt'] });
    expect(r.warnings).toEqual([]);
    expect(text(harness.fake.fs.peek(`${fakeRoot}/a.txt`))).toBe('a\n');
    expect(harness.fake.fs.peek(`${fakeRoot}/untracked ü.txt`)).toBeUndefined();
    expect((await harness.runner.undo()).ok).toBe(true);
    expect(text(harness.fake.fs.peek(`${fakeRoot}/a.txt`))).toBe('precious edit\r\n');
    expect(text(harness.fake.fs.peek(`${fakeRoot}/untracked ü.txt`))).toBe('new file\n');
    expect(state(harness).trackedHashes).toEqual(dirty.trackedHashes);
    const redo = await harness.runner.redo();
    expect(redo.ok).toBe(true);
    expect(text(harness.fake.fs.peek(`${fakeRoot}/a.txt`))).toBe('a\n');
    // The re-executed redo took a new backup, so undo works again.
    expect((await harness.runner.undo()).ok).toBe(true);
    expect(text(harness.fake.fs.peek(`${fakeRoot}/a.txt`))).toBe('precious edit\r\n');
  });

  it('refuses a re-executing redo when the state moved, and propagates its failures', async () => {
    const harness = await setup();
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'edit\n' });
    await run(harness, 'stage', { files: { 'src/b.txt': 'staged\n' } });
    await run(harness, 'reset', { mode: 'hard', steps: 0 });
    expect(text(harness.fake.fs.peek(`${fakeRoot}/a.txt`))).toBe('a\n');
    expect((await harness.runner.undo()).ok).toBe(true);
    expect(text(harness.fake.fs.peek(`${fakeRoot}/a.txt`))).toBe('edit\n');
    harness.fake.failNext('refUpdate.mktree', 'Io');
    expect(code(await harness.runner.redo())).toBe('Io');
    harness.fake.failNext('reset.reset', 'Io');
    expect(code(await harness.runner.redo())).toBe('Io');
    let heads = 0;
    const original = harness.fake.engine.discovery.head.bind(harness.fake.engine.discovery);
    const spy = vi.spyOn(harness.fake.engine.discovery, 'head').mockImplementation((...a) => {
      heads++;
      return heads === 3
        ? Promise.resolve(
            err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } })),
          )
        : original(...a);
    });
    expect(code(await harness.runner.redo())).toBe('Io');
    spy.mockRestore();
    harness.fake.commitFiles({ 'moved.txt': 'm\n' });
    expect(code(await harness.runner.redo())).toBe('UndoConflict');
  });

  it('a re-executing redo runs the handler preconditions again', async () => {
    let calls = 0;
    h = await setup({
      handlers: [
        probeHandler({
          type: 'clean',
          touches: ['worktree'],
          discards: [{ path: '.' }],
          preconditions: () => {
            calls++;
            return Promise.resolve(
              calls === 2
                ? err(AppError.create({ code: 'Conflict', message: { key: 'k', fallback: 'no' } }))
                : ok([]),
            );
          },
        }),
      ],
    });
    const harness = h;
    harness.fake.fs.seed({ [`${fakeRoot}/a.txt`]: 'edit\n' });
    await run(harness, 'clean', {});
    expect((await harness.runner.undo()).ok).toBe(true);
    expect(code(await harness.runner.redo())).toBe('Conflict');
    expect(harness.journal.entries(harness.session).map((e) => e.status)).toEqual(['undone']);
    expect((await harness.runner.redo()).ok).toBe(true);
    expect(calls).toBe(3);
  });

  it('undoes a hard reset: refs, index and the dirty worktree files (backupOnly)', async () => {
    const harness = await setup();
    const first = harness.fake.headOid();
    harness.fake.commitFiles({ 'a.txt': 'a2\n' });
    harness.fake.fs.seed({ [`${fakeRoot}/src/b.txt`]: 'dirty\n' });
    const before = state(harness);
    await run(harness, 'reset', { mode: 'hard', steps: 1 });
    expect(harness.fake.headOid()).toBe(first);
    expect(text(harness.fake.fs.peek(`${fakeRoot}/src/b.txt`))).toBe('b\n');
    expect((await harness.runner.undo()).ok).toBe(true);
    const after = state(harness);
    expect(after.head).toEqual(before.head);
    expect(after.refs).toEqual(before.refs);
    expect(after.index).toEqual(before.index);
    // The dirty file comes back from the backup; clean files are not part of the guarantee.
    expect(after.trackedHashes['src/b.txt']).toBe(before.trackedHashes['src/b.txt']);
  });

  it('uses the handler undo and redo when it has them', async () => {
    const undo = vi.fn(() => Promise.resolve(ok(undefined)));
    const redo = vi.fn(() => Promise.resolve(ok('again')));
    h = await setup({
      handlers: [
        probeHandler({
          type: 'hooks.setEnabled',
          undo,
          redo,
          execute: () => Promise.resolve(ok('first')),
        }),
      ],
    });
    const harness = h;
    await harness.runner.run({ type: 'hooks.setEnabled', params: { n: 7 } });
    expect((await harness.runner.undo()).ok).toBe(true);
    expect(undo).toHaveBeenCalledWith(
      expect.anything(),
      { n: 7 },
      expect.objectContaining({ refsMode: 'list' }),
      'first',
    );
    expect((await harness.runner.redo()).ok).toBe(true);
    expect(redo).toHaveBeenCalledWith(expect.anything(), { n: 7 }, expect.anything(), 'first');
    expect(harness.journal.entries(harness.session).map((e) => e.status)).toEqual(['done']);
  });

  it('reports handler undo and redo failures', async () => {
    let failing = true;
    const result = () =>
      Promise.resolve(
        failing
          ? err(AppError.create({ code: 'Conflict', message: { key: 'k', fallback: 'f' } }))
          : ok(undefined),
      );
    h = await setup({
      handlers: [probeHandler({ type: 'hooks.setEnabled', undo: result, redo: result })],
    });
    const harness = h;
    await harness.runner.run({ type: 'hooks.setEnabled', params: {} });
    expect(code(await harness.runner.undo())).toBe('Conflict');
    failing = false;
    expect((await harness.runner.undo()).ok).toBe(true);
    failing = true;
    expect(code(await harness.runner.redo())).toBe('Conflict');
  });

  it('refuses entries whose stored params no longer validate', async () => {
    h = await setup({
      handlers: [
        probeHandler({
          type: 'hooks.setEnabled',
          schema: z.object({ n: z.number() }),
          undo: () => Promise.resolve(ok(undefined)),
        }),
        probeHandler({ type: 'hooks.setHooksPath', schema: z.object({ n: z.number() }) }),
      ],
    });
    const harness = h;
    await harness.runner.run({ type: 'hooks.setEnabled', params: { n: 1 } });
    const name = await journalName(harness);
    const lines = await harness.store.readLines(name);
    if (!lines.ok) throw new Error('lines');
    const last = JSON.parse(lines.value.at(-1) ?? '{}') as Record<string, unknown>;
    // Custom undo needs valid params.
    await harness.store.appendLine(name, JSON.stringify({ ...last, id: 't1', params: { n: 'x' } }));
    expect(code(await harness.runner.undo())).toBe('PreconditionFailed');
    // The generic undo does not need them; the generic redo validates them again.
    await harness.store.appendLine(
      name,
      JSON.stringify({ ...last, id: 't2', type: 'hooks.setHooksPath', params: { n: 'x' } }),
    );
    expect((await harness.runner.undo()).ok).toBe(true);
    expect(code(await harness.runner.redo())).toBe('PreconditionFailed');
  });

  it('undoes generically when the handler is no longer registered', async () => {
    h = await setup();
    const harness = h;
    await run(harness, 'branch.create', { name: 'feature' });
    const reg = new (await import('./registry.js')).CommandRegistry();
    const executor = new (await import('./executor.js')).CommandExecutor({
      registry: reg,
      journal: harness.journal,
      snapshots: harness.snapshots,
      clock: harness.clock,
      logger: harness.session.logger,
      metrics: harness.session.metrics,
      fs: harness.fake.fs,
    });
    expect((await harness.journal.undo(harness.session, executor)).ok).toBe(true);
    expect(harness.fake.refs.has('refs/heads/feature')).toBe(false);
    expect((await harness.journal.redo(harness.session, executor)).ok).toBe(true);
    expect(harness.fake.refs.has('refs/heads/feature')).toBe(true);
  });

  it('returns NotFound when the snapshot was pruned, and Stale when the history moved', async () => {
    const harness = await setup();
    const created = await run(harness, 'branch.create', { name: 'feature' });
    // Prune drops the snapshot and gc removes its objects.
    await harness.snapshots.prune(harness.context(), { count: 0, days: 0 });
    const entry = harness.journal.entries(harness.session).find((e) => e.id === created.opId);
    harness.fake.objects.delete(entry?.snapshotCommit ?? '');
    expect(code(await harness.runner.undo())).toBe('NotFound');
    await run(harness, 'branch.create', { name: 'other' });
    const real = harness.journal.load.bind(harness.journal);
    vi.spyOn(harness.journal, 'load').mockImplementationOnce(async (...a) => {
      const r = await real(...a);
      return r.ok ? ok(r.value.map((e) => ({ ...e, id: `${e.id}-old` }))) : r;
    });
    const stale = await harness.runner.undo();
    expect(stale.ok ? undefined : stale.error).toMatchObject({ code: 'Stale', retryable: true });
  });

  it('warns when the undo marker cannot be written', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    harness.store.failNext('appendLine', 'Io');
    const r = await harness.runner.undo();
    expect(
      r.ok && (r.value as { warnings: { code: string }[] }).warnings.map((w) => w.code),
    ).toEqual(['journal.markerFailed']);
    // The journal still says done, so a second undo is refused by compare-and-swap.
    expect(code(await harness.runner.undo())).toBe('UndoConflict');
  });

  it('propagates journal and snapshot read failures inside the step', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'feature' });
    harness.store.failNext('readLines', 'Io');
    expect(code(await harness.runner.undo())).toBe('Io');
    harness.fake.failNext('blob.read', 'Io');
    expect(code(await harness.runner.undo())).toBe('Io');
    // load succeeds, the read inside the step fails.
    const real = harness.store.readLines.bind(harness.store);
    let n = 0;
    vi.spyOn(harness.store, 'readLines').mockImplementation((...a) => {
      n++;
      return n === 2
        ? Promise.resolve(
            err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } })),
          )
        : real(...a);
    });
    expect(code(await harness.runner.undo())).toBe('Io');
    vi.restoreAllMocks();
    harness.fake.failNext('blob.read', 'Io');
    const ok1 = await harness.runner.undo();
    expect(code(ok1)).toBe('Io');
    // refsOf failure in redo.
    expect((await harness.runner.undo()).ok).toBe(true);
    let reads = 0;
    const realRead = harness.fake.engine.blob.read.bind(harness.fake.engine.blob);
    vi.spyOn(harness.fake.engine.blob, 'read').mockImplementation((...a) => {
      reads++;
      return reads === 2
        ? Promise.resolve(
            err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } })),
          )
        : realRead(...a);
    });
    expect(code(await harness.runner.redo())).toBe('Io');
    vi.restoreAllMocks();
    harness.fake.failNext('blob.read', 'Io');
    expect(code(await harness.runner.redo())).toBe('Io');
    harness.store.failNext('read', 'Io');
    expect(code(await harness.runner.redo())).toBe('Io');
    // Identity failure on the way in.
    harness.journal.forget(harness.session);
    harness.fake.fs.failNext('readText', 'Cancelled');
    expect(code(await harness.runner.redo())).toBe('Cancelled');
  });
});

describe('UndoJournal.prune', () => {
  it('keeps the newest N entries in a new segment, including the redo branch', async () => {
    const harness = await setup();
    for (const n of ['a', 'b', 'c', 'd']) await run(harness, 'branch.create', { name: n });
    await harness.runner.undo();
    expect(await harness.journal.prune(harness.session, { count: 2 })).toEqual({
      ok: true,
      value: undefined,
    });
    const loaded = await harness.journal.load(harness.session);
    expect(loaded.ok ? loaded.value.map((e) => [e.params, e.status]) : undefined).toEqual([
      [{ name: 'c' }, 'done'],
      [{ name: 'd' }, 'undone'],
    ]);
    const id = await harness.journal.repoIdentity(harness.session);
    const head = await harness.store.read(`undo-journal/${id.ok ? id.value : ''}/main/head`);
    expect(head.ok ? head.value?.doc : undefined).toEqual({ v: 1, segment: 1 });
    // The stack still works after the rewrite.
    expect((await harness.runner.redo()).ok).toBe(true);
    expect(harness.fake.refs.has('refs/heads/d')).toBe(true);
    await run(harness, 'branch.create', { name: 'e' });
    expect(harness.journal.entries(harness.session).map((e) => e.params)).toEqual([
      { name: 'c' },
      { name: 'd' },
      { name: 'e' },
    ]);
  });

  it('drops entries older than the age limit; no-op when everything is kept', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'old' });
    await harness.clock.advance(5 * 86_400_000);
    await run(harness, 'branch.create', { name: 'new' });
    const writes = harness.store.writes.length;
    expect((await harness.journal.prune(harness.session, { count: 10, days: 30 })).ok).toBe(true);
    expect(harness.store.writes.length).toBe(writes);
    expect((await harness.journal.prune(harness.session, { count: 10, days: 1 })).ok).toBe(true);
    expect(harness.journal.entries(harness.session).map((e) => e.params)).toEqual([
      { name: 'new' },
    ]);
    expect((await harness.journal.prune(harness.session, { count: 0 })).ok).toBe(true);
    expect(harness.journal.entries(harness.session)).toEqual([]);
  });

  it('fails with Stale when another writer moved the head, and propagates store failures', async () => {
    const harness = await setup();
    await run(harness, 'branch.create', { name: 'a' });
    await run(harness, 'branch.create', { name: 'b' });
    harness.store.failNext('write', 'Stale');
    expect(code(await harness.journal.prune(harness.session, { count: 1 }))).toBe('Stale');
    harness.store.failNext('appendLine', 'Io');
    expect(code(await harness.journal.prune(harness.session, { count: 1 }))).toBe('Io');
    harness.store.failNext('readLines', 'Io');
    expect(code(await harness.journal.prune(harness.session, { count: 1 }))).toBe('Io');
    harness.journal.forget(harness.session);
    harness.fake.fs.failNext('readText', 'Cancelled');
    expect(code(await harness.journal.prune(harness.session, { count: 1 }))).toBe('Cancelled');
    const ac = new AbortController();
    ac.abort();
    expect(
      code(await harness.journal.prune(harness.session, { count: 1 }, { signal: ac.signal })),
    ).toBe('Cancelled');
  });
});

describe('UndoJournal with a fresh store', () => {
  it('works with a store shared by two harnesses', async () => {
    const store = new InMemoryDocumentStore();
    const a = await makeHarness({ store });
    try {
      a.fake.commitFiles({ 'a.txt': 'a\n' });
      await a.runner.run({ type: 'branch.create', params: { name: 'x' } });
      expect(a.journal.entries(a.session)).toHaveLength(1);
    } finally {
      await a.dispose();
    }
  });
});
