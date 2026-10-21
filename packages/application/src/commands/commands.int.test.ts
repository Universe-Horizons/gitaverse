/**
 * Integration tests of the command pipeline on real temporary repositories (isolated git
 * environment from `@git-averse/git-fixtures`), through a test CLI engine.
 */
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  createTestSession,
  nodeFileSystem,
  type TestSession,
} from '@git-averse/application-testing';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  removeWithRetry,
  withExternalGit,
  type IsolatedGitEnv,
  type ObservableState,
  type Repo,
} from '@git-averse/git-fixtures';
import type { ClockPort } from '@git-averse/ports';

import { cliEngine } from './__fixtures__/cli-engine.js';
import { FileDocumentStore } from './__fixtures__/file-store.js';
import { sampleHandlers } from './__fixtures__/sample-handlers.js';
import { UndoBackupStrategy } from './backup.js';
import { CommandExecutor } from './executor.js';
import { neverAborts } from './internal/abort.js';
import { commandEngine } from './internal/support.js';
import { UndoJournal } from './journal.js';
import { CommandRegistry } from './registry.js';
import { SnapshotStore, undoRefName } from './snapshot-store.js';
import type { CommandContext, CommandKind } from './types.js';

const realClock: ClockPort = {
  now: () => Date.now(),
  monotonic: () => performance.now(),
  setTimeout: (fn, ms) => {
    const t = setTimeout(fn, ms);
    return {
      release: () => {
        clearTimeout(t);
      },
    };
  },
  setInterval: (fn, ms) => {
    const t = setInterval(fn, ms);
    return {
      release: () => {
        clearInterval(t);
      },
    };
  },
};

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

interface Pipeline {
  readonly repo: Repo;
  readonly session: TestSession;
  readonly registry: CommandRegistry;
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  readonly snapshots: SnapshotStore;
  readonly storeDir: string;
  run(type: CommandKind, params: unknown): ReturnType<CommandExecutor['run']>;
  undo(): ReturnType<UndoJournal['undo']>;
  redo(): ReturnType<UndoJournal['redo']>;
  context(): CommandContext;
}

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

function wire(session: TestSession, storeDir: string) {
  const registry = new CommandRegistry();
  for (const h of sampleHandlers(nodeFileSystem)) registry.register(h);
  const snapshots = new SnapshotStore(realClock, {
    backup: new UndoBackupStrategy(nodeFileSystem),
  });
  const journal = new UndoJournal(new FileDocumentStore(storeDir), realClock, nodeFileSystem);
  const executor = new CommandExecutor({
    registry,
    journal,
    snapshots,
    clock: realClock,
    logger: session.logger,
    metrics: session.metrics,
    fs: nodeFileSystem,
  });
  return { registry, snapshots, journal, executor };
}

async function open(
  build?: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
): Promise<Pipeline> {
  const base = RepoFixture.in(env)
    .commit('a', { files: { 'README.md': 'hello\n', 'src/index.ts': 'export {};\n' } })
    .branch('feature', { at: 'a' });
  const repo = await (build === undefined ? base : build(base)).build();
  const storeDir = await mkdtemp(join(tmpdir(), 'git-averse-journal-'));
  const session = await createTestSession({ engine: cliEngine(repo), repo });
  cleanups.push(async () => {
    await session.dispose();
    await repo.dispose();
    await removeWithRetry(storeDir);
  });
  const { registry, snapshots, journal, executor } = wire(session, storeDir);
  return {
    repo,
    session,
    registry,
    executor,
    journal,
    snapshots,
    storeDir,
    run: (type, params) => executor.run(session, { type, params }),
    undo: () => journal.undo(session, executor),
    redo: () => journal.redo(session, executor),
    context: () => ({
      session,
      engine: commandEngine(session.engine),
      signal: neverAborts,
      output: () => undefined,
      progress: () => undefined,
      logger: session.logger,
    }),
  };
}

/** `observableState` without our own undo ref. */
async function state(repo: Repo): Promise<ObservableState> {
  const s = await repo.state();
  const refs = Object.fromEntries(Object.entries(s.refs).filter(([name]) => name !== undoRefName));
  return { ...s, refs };
}

async function refNames(repo: Repo): Promise<string[]> {
  const r = await repo.git(['for-each-ref', '--format=%(refname)']);
  return new TextDecoder()
    .decode(r.stdout)
    .split('\n')
    .filter((l) => l !== '');
}

async function objectExists(repo: Repo, oid: string): Promise<boolean> {
  const r = await repo.git(['cat-file', '-e', oid], { expectFail: true });
  return r.code === 0;
}

function must<T>(
  r: { ok: true; value: T } | { ok: false; error: { code: string; message: { fallback: string } } },
): T {
  if (!r.ok) throw new Error(`${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

describe('command pipeline on real repositories', () => {
  it('undo and redo of ref-moving commands restore observableState', async () => {
    const p = await open();
    const s0 = await state(p.repo);
    must(
      await p.run('commit', { message: 'two', files: { 'docs/ü with space.md': 'unicode\r\n' } }),
    );
    const s1 = await state(p.repo);
    must(await p.run('branch.create', { name: 'topic/x' }));
    const s2 = await state(p.repo);
    expect(s2.refs['refs/heads/topic/x']).toBe(s1.head.oid);
    must(await p.undo());
    expect(await state(p.repo)).toEqual(s1);
    must(await p.undo());
    const back = await state(p.repo);
    expect(back.head).toEqual(s0.head);
    expect(back.refs).toEqual(s0.refs);
    expect(back.index).toEqual(s0.index);
    must(await p.redo());
    const re1 = await state(p.repo);
    expect(re1.refs).toEqual(s1.refs);
    expect(re1.index).toEqual(s1.index);
    must(await p.redo());
    expect((await state(p.repo)).refs).toEqual(s2.refs);
  });

  it('refs/git-averse/undo is the only extra ref and is never listed by the refs port', async () => {
    const p = await open();
    const before = await refNames(p.repo);
    must(await p.run('tag.create', { name: 'v1' }));
    must(await p.run('tag.move', { name: 'v1' }));
    const after = await refNames(p.repo);
    expect(after.filter((n) => !before.includes(n)).sort()).toEqual([
      'refs/git-averse/undo',
      'refs/tags/v1',
    ]);
    const listed = must(await p.session.engine.refs.list(p.session.info));
    expect(listed.map((r) => r.name)).not.toContain(undoRefName);
    must(await p.undo());
    must(await p.undo());
    const final = await refNames(p.repo);
    expect(final.filter((n) => !before.includes(n))).toEqual(['refs/git-averse/undo']);
  });

  it('the snapshot chain survives git gc --prune=now, with index trees and backups', async () => {
    const p = await open();
    await writeFile(join(p.repo.path, 'README.md'), 'dirty edit\n');
    await writeFile(join(p.repo.path, 'scratch.txt'), 'untracked\n');
    must(await p.run('stage', { files: { 'staged.txt': 'staged\n' } }));
    must(await p.run('reset', { mode: 'hard', steps: 0 }));
    must(await p.run('branch.create', { name: 'kept' }));
    const snaps = must(await p.snapshots.list(p.context()));
    expect(snaps).toHaveLength(3);
    // Make the objects loose-unreachable candidates, then collect garbage.
    await p.repo.git(['reflog', 'expire', '--expire=now', '--all']);
    await p.repo.git(['gc', '--prune=now', '--quiet']);
    const after = must(await p.snapshots.list(p.context()));
    expect(after.map((s) => s.id)).toEqual(snaps.map((s) => s.id));
    for (const s of after) {
      expect(await objectExists(p.repo, s.refs)).toBe(true);
      if (s.indexTree !== undefined) expect(await objectExists(p.repo, s.indexTree)).toBe(true);
      if (s.backup !== undefined) expect(await objectExists(p.repo, s.backup)).toBe(true);
      must(await p.snapshots.refsOf(p.context(), s));
    }
    expect(after.some((s) => s.backup !== undefined)).toBe(true);
    // Undo still works after gc: the reset brings back the dirty files from the backup.
    must(await p.undo());
    must(await p.undo());
    expect(await readFile(join(p.repo.path, 'README.md'), 'utf8')).toBe('dirty edit\n');
    expect(await readFile(join(p.repo.path, 'scratch.txt'), 'utf8')).toBe('untracked\n');
  });

  it('refuses with UndoConflict after an external commit and changes nothing', async () => {
    const p = await open();
    must(await p.run('commit', { message: 'ours', files: { 'ours.txt': 'o\n' } }));
    await withExternalGit(p.repo, async (git) => {
      await writeFile(join(p.repo.path, 'theirs.txt'), 't\n');
      await git(['add', 'theirs.txt']);
      await git(['commit', '-m', 'theirs']);
    });
    const before = await state(p.repo);
    const r = await p.undo();
    expect(r.ok ? undefined : r.error.code).toBe('UndoConflict');
    expect(await state(p.repo)).toEqual(before);
  });

  it('backs up untracked and ignored files and restores them on undo', async () => {
    const p = await open((b) => b.commit('ignore', { files: { '.gitignore': 'build/\n' } }));
    await writeFile(join(p.repo.path, 'README.md'), 'local\r\nchanges\r\n');
    await writeFile(join(p.repo.path, 'notes ü 😀.txt'), 'untracked notes\n');
    await p.repo.git(['config', 'core.autocrlf', 'false']);
    const { mkdir } = await import('node:fs/promises');
    await mkdir(join(p.repo.path, 'build'), { recursive: true });
    await writeFile(join(p.repo.path, 'build', 'out.log'), 'ignored output\n');
    const r = must(
      await p.run('discard', { paths: ['README.md', 'notes ü 😀.txt', 'build'], ignored: true }),
    );
    expect(r.warnings).toEqual([]);
    expect(await readFile(join(p.repo.path, 'README.md'), 'utf8')).toBe('hello\n');
    expect(existsSync(join(p.repo.path, 'notes ü 😀.txt'))).toBe(false);
    expect(existsSync(join(p.repo.path, 'build', 'out.log'))).toBe(false);
    const entry = p.journal.entries(p.session).at(-1);
    const snap = must(await p.snapshots.read(p.context(), entry?.snapshot ?? ''));
    expect([...snap.backupPaths].sort()).toEqual(['README.md', 'build/out.log', 'notes ü 😀.txt']);
    must(await p.undo());
    expect(await readFile(join(p.repo.path, 'README.md'), 'utf8')).toBe('local\r\nchanges\r\n');
    expect(await readFile(join(p.repo.path, 'notes ü 😀.txt'), 'utf8')).toBe('untracked notes\n');
    expect(await readFile(join(p.repo.path, 'build', 'out.log'), 'utf8')).toBe('ignored output\n');
  });

  it('the journal survives a restart (a second UndoJournal over the same store)', async () => {
    const p = await open();
    const s0 = await state(p.repo);
    must(await p.run('branch.create', { name: 'restart' }));
    must(await p.run('commit', { message: 'c', files: { 'c.txt': 'c\n' } }));
    const fresh = wire(p.session, p.storeDir);
    const loaded = must(await fresh.journal.load(p.session));
    expect(loaded.map((e) => e.type)).toEqual(['branch.create', 'commit']);
    must(await fresh.journal.undo(p.session, fresh.executor));
    must(await fresh.journal.undo(p.session, fresh.executor));
    const s = await state(p.repo);
    expect(s.refs).toEqual(s0.refs);
    expect(s.index).toEqual(s0.index);
    // The id is pinned in the repository on the first write and shared by both instances.
    const pinned = await readFile(join(p.repo.commonDir, 'git-averse', 'id'), 'utf8');
    expect(must(await fresh.journal.repoIdentity(p.session))).toBe(pinned.trim());
  });

  it('prune keeps the newest snapshots; the old ones become unreachable', async () => {
    const p = await open();
    for (const name of ['p1', 'p2', 'p3', 'p4']) must(await p.run('branch.create', { name }));
    const all = must(await p.snapshots.list(p.context()));
    expect(all).toHaveLength(4);
    must(await p.snapshots.prune(p.context(), { count: 2, days: 365 }));
    must(await p.journal.prune(p.session, { count: 2 }));
    const kept = must(await p.snapshots.list(p.context()));
    expect(kept.map((s) => s.id)).toEqual(all.slice(0, 2).map((s) => s.id));
    await p.repo.git(['reflog', 'expire', '--expire=now', '--all']);
    await p.repo.git(['gc', '--prune=now', '--quiet']);
    for (const old of all.slice(2)) expect(await objectExists(p.repo, old.commit)).toBe(false);
    for (const s of kept) expect(await objectExists(p.repo, s.commit)).toBe(true);
    // The kept entries still undo (their snapshot hints are stale; the walk finds them).
    must(await p.undo());
    must(await p.undo());
    expect((await p.undo()).ok).toBe(false);
    expect(await refNames(p.repo)).toEqual(
      expect.arrayContaining(['refs/heads/p1', 'refs/heads/p2']),
    );
  });

  it('refuses with IndexLocked while another process holds index.lock', async () => {
    const p = await open();
    const lock = join(p.repo.gitDir, 'index.lock');
    await writeFile(lock, '');
    const r = await p.run('stage', { files: { 'x.txt': 'x\n' } });
    expect(r.ok ? undefined : r.error.code).toBe('IndexLocked');
    await rm(lock);
    must(await p.run('stage', { files: { 'x.txt': 'x\n' } }));
  });

  it('opening and reading never write the repository identity', async () => {
    const p = await open();
    must(await p.journal.load(p.session));
    must(await p.journal.repoIdentity(p.session));
    expect(existsSync(join(p.repo.commonDir, 'git-averse', 'id'))).toBe(false);
    must(await p.run('tag.create', { name: 'first-write' }));
    expect(existsSync(join(p.repo.commonDir, 'git-averse', 'id'))).toBe(true);
  });
});
