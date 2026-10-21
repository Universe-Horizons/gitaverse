/**
 * End-to-end: the core as the future UI drives it. `createCore` with the real git CLI engines,
 * real files and real watchers, the read, app-state and local method groups, and clients over
 * each transport (in process, and a `MessagePort` like a worker or Electron utility process).
 *
 * One session per transport walks a repository with branches and a merge through reading
 * (graph, log, refs, status, diffs), staging files and single hunks, commits (amend included),
 * branches, tags, stashes, reset and revert, and undo/redo of each, collecting the events a UI
 * listens to. The error paths (not a repository, `index.lock`, checkout of a dirty tree) and
 * cancellation (of reads, of a queued command by signal and by `commands.cancel`) follow.
 */
import { readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { MessageChannel } from 'node:worker_threads';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  ApiClient,
  InProcessTransport,
  MessagePortTransport,
  graphRowsFromDto,
} from '@git-averse/api';
import type { CoreEvents, CoreMethods } from '@git-averse/api-local';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type ObservableState,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import { bootRealCore, must, mustErr } from '../__fixtures__/helpers.js';
import type { Core } from '../core.js';

type Client = ApiClient<CoreMethods, CoreEvents>;

let iso: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  iso = await makeIsolatedGitEnv();
});

afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});

afterAll(async () => {
  await iso.dispose();
});

const transports = {
  'in-process': (core: Core): Client => {
    const [client, server] = InProcessTransport.pair();
    core.server.attach(server);
    return new ApiClient<CoreMethods, CoreEvents>(client);
  },
  'message-port': (core: Core): Client => {
    const channel = new MessageChannel();
    core.server.attach(new MessagePortTransport(channel.port1));
    const client = new ApiClient<CoreMethods, CoreEvents>(new MessagePortTransport(channel.port2));
    cleanup.push(() => {
      channel.port2.close();
      return Promise.resolve();
    });
    return client;
  },
} as const;
type TransportKind = keyof typeof transports;

/** Events a UI subscribes to, in arrival order. */
const uiEvents = [
  'repo.changed',
  'graph.replaced',
  'op.started',
  'op.output',
  'op.finished',
  'journal.changed',
] as const;
interface UiEvent {
  readonly name: (typeof uiEvents)[number];
  readonly payload: unknown;
}

interface Ui {
  readonly repo: Repo;
  readonly core: Core;
  readonly client: Client;
  readonly repoId: string;
  readonly events: UiEvent[];
  /** The repository as git sees it, without the core's own refs (`refs/git-averse/*`). */
  state(): Promise<ObservableState>;
  text(rel: string): Promise<string>;
  git(args: readonly string[]): Promise<string>;
}

async function open(builder: RepoFixtureBuilder, kind: TransportKind = 'in-process'): Promise<Ui> {
  const repo = await builder.build();
  cleanup.push(() => repo.dispose());
  const { core, appDataDir } = await bootRealCore(iso);
  cleanup.push(async () => {
    await core.dispose();
    await rm(appDataDir, { recursive: true, force: true });
  });
  const client = transports[kind](core);
  cleanup.push(() => {
    client.dispose();
    return Promise.resolve();
  });
  const events: UiEvent[] = [];
  for (const name of uiEvents)
    client.on(name, (payload: unknown) => events.push({ name, payload }));
  const opened = must(await client.call('repos.open', { path: repo.path }));
  // The OS watchers arm asynchronously; give them a moment before the first external change.
  await new Promise((r) => setTimeout(r, 300));
  return {
    repo,
    core,
    client,
    repoId: opened.repoId,
    events,
    state: async () => {
      const s = await repo.state();
      const refs: Record<string, string> = {};
      for (const [k, v] of Object.entries(s.refs)) {
        if (!k.startsWith('refs/git-averse/')) refs[k] = v;
      }
      return { ...s, refs };
    },
    text: (rel) => readFile(join(repo.path, rel), 'utf8'),
    git: async (args) => new TextDecoder().decode((await repo.git(args)).stdout).trim(),
  };
}

/** Twelve numbered lines: edits to line 1 and line 12 make two hunks with default context. */
const twelve = Array.from({ length: 12 }, (_, i) => `line ${String(i + 1)}\n`).join('');

/** History with a feature branch merged into main (no fast-forward) and an annotated tag. */
function mergedHistory(): RepoFixtureBuilder {
  return RepoFixture.in(iso)
    .commit('a', { files: { 'README.md': 'hello\n', 'notes.txt': twelve } })
    .commit('b', { files: { 'src/app.ts': 'export const v = 1;\n' } })
    .branch('feature', { at: 'b', checkout: true })
    .commit('f1', { files: { 'feature.txt': 'feature work\n' } })
    .checkout('main')
    .commit('c', { files: { 'docs/guide.md': '# Guide\n' } })
    .merge('feature', { noFf: true, label: 'm' })
    .tag('v1', { message: 'release one' });
}

describe.each(Object.keys(transports) as TransportKind[])('a UI session over %s', (kind) => {
  it('reads, stages, commits, branches, tags, stashes, resets, reverts, undoes and redoes', async () => {
    const ui = await open(mergedHistory(), kind);
    const { client, repoId, repo } = ui;

    // --- read: graph with the merge, log, refs ---------------------------------------------
    const handle = must(await client.call('graph.open', { repoId, order: 'topo' }));
    expect(handle.complete).toBe(true);
    const rows = graphRowsFromDto(
      must(await client.call('graph.rows', { handle: handle.id, from: 0, to: 50 })),
    ).filter((r) => r.synthetic === undefined);
    expect(rows.map((r) => r.oid)).toHaveLength(5);
    const top = rows[0];
    expect(top?.oid).toBe(repo.oid('m'));
    expect(top?.isMerge).toBe(true);
    expect(top?.labels.map((l) => l.name)).toEqual(expect.arrayContaining(['main', 'v1']));
    expect(rows.some((r) => r.lane > 0)).toBe(true);
    expect(top?.edges.some((e) => e.kind === 'merge')).toBe(true);
    const feature = rows.find((r) => r.oid === repo.oid('f1'));
    expect(feature?.labels.map((l) => l.name)).toContain('feature');

    const log = must(await client.call('commits.search', { repoId, query: { refs: 'all' } }));
    expect(log.items.map((c) => c.oid)).toEqual(
      expect.arrayContaining(['a', 'b', 'c', 'f1', 'm'].map((l) => repo.oid(l))),
    );
    const details = must(await client.call('commit.details', { repoId, oid: repo.oid('m') }));
    expect(details.commit.parents).toHaveLength(2);

    const refs = must(await client.call('refs.list', { repoId }));
    expect(refs.local.map((r) => r.name).sort()).toEqual(['refs/heads/feature', 'refs/heads/main']);
    expect(refs.tags.map((r) => r.name)).toEqual(['refs/tags/v1']);
    expect(must(await client.call('status.get', { repoId })).entries).toEqual([]);

    // --- an external edit: repo.changed, status, diffs ---------------------------------------
    const edited = twelve.replace('line 1\n', 'line one\n').replace('line 12\n', 'line twelve\n');
    await writeFile(join(repo.path, 'notes.txt'), edited);
    await writeFile(join(repo.path, 'new file.txt'), 'brand new\n');
    await eventually(
      () =>
        ui.events.some(
          (e) =>
            e.name === 'repo.changed' &&
            (e.payload as { areas: string[] }).areas.includes('worktree'),
        ),
      { timeoutMs: 15_000 },
    );
    const dirty = must(await client.call('status.get', { repoId }));
    expect(dirty.entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
      ['notes.txt', '.', 'M'],
      ['new file.txt', '?', '?'],
    ]);
    const worktreeDiff = must(
      await client.call('diff.file', { repoId, spec: { kind: 'worktree' }, path: 'notes.txt' }),
    );
    expect(worktreeDiff.hunks).toHaveLength(2);
    const summary = must(await client.call('diff.summary', { repoId, spec: { kind: 'worktree' } }));
    expect(summary.files.map((f) => f.path)).toContain('notes.txt');

    // --- stage one hunk, then a whole file -----------------------------------------------------
    const beforeStaging = await ui.state();
    must(
      await client.call('staging.stageHunks', {
        repoId,
        selection: { path: 'notes.txt', hunks: [{ index: 0 }] },
      }),
    );
    const staged = must(
      await client.call('diff.file', { repoId, spec: { kind: 'index' }, path: 'notes.txt' }),
    );
    expect(staged.hunks).toHaveLength(1);
    expect(staged.hunks[0]?.lines.some((l) => l.kind === 'add' && l.text === 'line one')).toBe(
      true,
    );
    const rest = must(
      await client.call('diff.file', { repoId, spec: { kind: 'worktree' }, path: 'notes.txt' }),
    );
    expect(rest.hunks).toHaveLength(1);
    expect(await ui.git(['show', ':notes.txt'])).toContain('line one');
    expect(await ui.git(['show', ':notes.txt'])).not.toContain('line twelve');

    must(await client.call('staging.stage', { repoId, paths: ['new file.txt'] }));
    const afterStaging = await ui.state();
    expect(
      must(await client.call('status.get', { repoId })).entries.map((e) => [
        e.path,
        e.index,
        e.worktree,
      ]),
    ).toEqual([
      ['new file.txt', 'A', '.'],
      ['notes.txt', 'M', 'M'],
    ]);

    // --- commit, then amend ------------------------------------------------------------------
    const committed = must(
      await client.call('commit.create', { repoId, message: 'Stage part of the notes' }),
    );
    const first = committed.value as string;
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(first);
    expect(await ui.git(['rev-parse', 'HEAD^'])).toBe(repo.oid('m'));
    const afterCommit = await ui.state();

    must(await client.call('staging.stage', { repoId, paths: ['notes.txt'] }));
    const beforeAmend = await ui.state();
    const amended = must(
      await client.call('commit.create', { repoId, message: 'All of the notes', amend: true }),
    );
    const second = amended.value as string;
    expect(second).not.toBe(first);
    expect(await ui.git(['rev-parse', 'HEAD^'])).toBe(repo.oid('m'));
    expect(await ui.git(['log', '-1', '--format=%s'])).toBe('All of the notes');
    expect(await ui.git(['show', 'HEAD:notes.txt'])).toContain('line twelve');
    expect(must(await client.call('status.get', { repoId })).entries).toEqual([]);
    const afterAmend = await ui.state();

    // The graph follows the commits (a new handle replaces the open one).
    await eventually(() => ui.events.some((e) => e.name === 'graph.replaced'), {
      timeoutMs: 15_000,
    });

    // --- undo the amend, the commit and the staging; redo all of it ------------------------
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(beforeAmend);
    expect((await ui.state()).head.oid).toBe(first);
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(afterCommit);
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(afterStaging);
    must(await client.call('undo.undo', { repoId }));
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(beforeStaging);
    expect(await ui.text('notes.txt')).toBe(edited);
    for (let i = 0; i < 5; i++) must(await client.call('undo.redo', { repoId }));
    expect(await ui.state()).toEqual(afterAmend);
    const journal = must(await client.call('undo.entries', { repoId })).entries;
    expect(journal.map((e) => e.type)).toEqual([
      'stageHunks',
      'stage',
      'commit',
      'stage',
      'commit',
    ]);
    expect(journal.every((e) => e.status === 'done')).toBe(true);

    // --- branches ----------------------------------------------------------------------------
    must(await client.call('branch.create', { repoId, name: 'topic', startPoint: 'feature' }));
    must(await client.call('branch.checkout', { repoId, target: 'topic' }));
    expect(await ui.git(['symbolic-ref', 'HEAD'])).toBe('refs/heads/topic');
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(repo.oid('f1'));
    must(await client.call('branch.rename', { repoId, from: 'topic', to: 'topic-renamed' }));
    expect(await ui.git(['symbolic-ref', 'HEAD'])).toBe('refs/heads/topic-renamed');
    must(await client.call('branch.checkout', { repoId, target: 'main' }));
    const beforeDelete = await ui.state();
    must(await client.call('branch.delete', { repoId, names: ['topic-renamed'] }));
    let names = must(await client.call('refs.list', { repoId })).local.map((r) => r.name);
    expect(names).not.toContain('refs/heads/topic-renamed');
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(beforeDelete);
    must(await client.call('undo.redo', { repoId }));
    names = must(await client.call('refs.list', { repoId })).local.map((r) => r.name);
    expect(names.sort()).toEqual(['refs/heads/feature', 'refs/heads/main']);

    // --- tags: lightweight, annotated, rename, move, delete -------------------------------
    must(await client.call('tag.create', { repoId, name: 'light', target: repo.oid('c') }));
    must(await client.call('tag.create', { repoId, name: 'v2', message: 'release two' }));
    expect(await ui.git(['cat-file', '-t', 'refs/tags/v2'])).toBe('tag');
    expect(await ui.git(['rev-parse', 'light^{commit}'])).toBe(repo.oid('c'));
    must(await client.call('tag.rename', { repoId, from: 'light', to: 'lighter' }));
    must(await client.call('tag.move', { repoId, name: 'lighter', target: repo.oid('a') }));
    expect(await ui.git(['rev-parse', 'lighter^{commit}'])).toBe(repo.oid('a'));
    must(await client.call('tag.delete', { repoId, names: ['lighter', 'v2'] }));
    expect(must(await client.call('refs.list', { repoId })).tags.map((t) => t.name)).toEqual([
      'refs/tags/v1',
    ]);
    must(await client.call('undo.undo', { repoId }));
    expect(
      must(await client.call('refs.list', { repoId }))
        .tags.map((t) => t.name)
        .sort(),
    ).toEqual(['refs/tags/lighter', 'refs/tags/v1', 'refs/tags/v2']);
    must(await client.call('undo.redo', { repoId }));

    // --- stash push and pop ------------------------------------------------------------------
    await writeFile(join(repo.path, 'README.md'), 'stashed change\n');
    await writeFile(join(repo.path, 'scratch.txt'), 'untracked\n');
    const beforeStash = await ui.state();
    must(
      await client.call('stash.push', { repoId, message: 'wip readme', includeUntracked: true }),
    );
    expect(await ui.text('README.md')).toBe('hello\n');
    expect(must(await client.call('status.get', { repoId })).entries).toEqual([]);
    const stashes = must(await client.call('stash.list', { repoId })).stashes;
    expect(stashes).toHaveLength(1);
    expect(stashes[0]?.message).toContain('wip readme');
    must(await client.call('stash.pop', { repoId, index: 0 }));
    expect(await ui.text('README.md')).toBe('stashed change\n');
    expect(await ui.text('scratch.txt')).toBe('untracked\n');
    expect(must(await client.call('stash.list', { repoId })).stashes).toEqual([]);
    expect(await ui.state()).toEqual(beforeStash);
    // Undo the pop (the stash comes back), then undo the push (the changes come back).
    must(await client.call('undo.undo', { repoId }));
    expect(must(await client.call('stash.list', { repoId })).stashes).toHaveLength(1);
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.text('README.md')).toBe('stashed change\n');
    must(
      await client.call('staging.discard', {
        repoId,
        target: { kind: 'paths', paths: 'all' },
        untracked: true,
      }),
    );
    expect(must(await client.call('status.get', { repoId })).entries).toEqual([]);

    // --- reset (hard) and revert -----------------------------------------------------------
    const tip = await ui.git(['rev-parse', 'HEAD']);
    const beforeReset = await ui.state();
    must(await client.call('history.reset', { repoId, target: repo.oid('c'), mode: 'hard' }));
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(repo.oid('c'));
    await expect(ui.text('feature.txt')).rejects.toThrow();
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(beforeReset);
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(tip);

    const reverted = must(await client.call('history.revert', { repoId, oids: [repo.oid('c')] }));
    expect(reverted.journalEntryId).toBeDefined();
    expect(await ui.git(['rev-parse', 'HEAD^'])).toBe(tip);
    await expect(ui.text('docs/guide.md')).rejects.toThrow();
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(beforeReset);
    must(await client.call('undo.redo', { repoId }));
    expect(await ui.git(['rev-parse', 'HEAD^'])).toBe(tip);

    // --- events a UI renders -------------------------------------------------------------
    await eventually(
      () =>
        ui.events.some(
          (e) => e.name === 'repo.changed' && (e.payload as { cause: string }).cause === 'command',
        ),
      { timeoutMs: 15_000 },
    );
    const seen = new Set(ui.events.map((e) => e.name));
    for (const name of ['op.started', 'op.finished', 'journal.changed', 'repo.changed']) {
      expect(seen.has(name as UiEvent['name'])).toBe(true);
    }
    const finished = ui.events.filter((e) => e.name === 'op.finished');
    const started = ui.events.filter((e) => e.name === 'op.started');
    expect(finished.length).toBe(started.length);
    expect(
      ui.events
        .filter((e) => e.name === 'repo.changed')
        .every((e) => (e.payload as { repoId: string }).repoId === repoId),
    ).toBe(true);
  });
});

describe('history over the real engine', () => {
  it('soft and mixed resets, the pushed-commit warning, and checking out a tag (detached), each undone', async () => {
    // a and b are pushed to origin; c and d are local only. Tag v1 points at b.
    const ui = await open(
      RepoFixture.in(iso)
        .commit('a', { files: { 'README.md': 'hello\n' } })
        .commit('b', { files: { 'b.txt': 'b\n' } })
        .remote('origin')
        .tag('v1', { at: 'b' })
        .commit('c', { files: { 'c.txt': 'c\n' } })
        .commit('d', { files: { 'd.txt': 'd\n' } }),
    );
    const { client, repoId, repo } = ui;
    const start = await ui.state();

    // Soft reset over a local-only commit: no warning, d's change stays staged.
    const soft = must(
      await client.call('history.reset', { repoId, target: repo.oid('c'), mode: 'soft' }),
    );
    expect(soft.warnings).toEqual([]);
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(repo.oid('c'));
    expect(
      must(await client.call('status.get', { repoId })).entries.map((e) => [e.path, e.index]),
    ).toEqual([['d.txt', 'A']]);
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(start);

    // Mixed reset below the pushed b, with unpublished commits on top: HEAD itself is not
    // published, so the warning comes from the dropped-commit listing (log.search a range).
    const mixed = must(
      await client.call('history.reset', { repoId, target: repo.oid('a'), mode: 'mixed' }),
    );
    expect(mixed.warnings.map((w) => w.code)).toEqual(['reset.dropsPublished']);
    expect(String(mixed.warnings[0]?.details?.['commits'])).toContain(repo.oid('b'));
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(repo.oid('a'));
    expect(
      must(await client.call('status.get', { repoId })).entries.map((e) => [
        e.path,
        e.index,
        e.worktree,
      ]),
    ).toEqual([
      ['b.txt', '?', '?'],
      ['c.txt', '?', '?'],
      ['d.txt', '?', '?'],
    ]);
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(start);

    // Checking out a tag detaches HEAD at its commit; undo returns to main.
    const detached = must(await client.call('branch.checkout', { repoId, target: 'v1' }));
    expect(detached.value).toMatchObject({ head: { kind: 'detached', oid: repo.oid('b') } });
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(repo.oid('b'));
    expect((await ui.state()).head.ref).toBeUndefined();
    await expect(ui.text('d.txt')).rejects.toThrow();
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(start);
    must(await client.call('undo.redo', { repoId }));
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(repo.oid('b'));
  });
});

describe('error paths', () => {
  it('opening a directory that is not a repository answers NotARepository', async () => {
    const ui = await open(scenarios.basic(RepoFixture.in(iso)));
    const plain = join(ui.repo.env['HOME'] ?? ui.repo.path, 'not a repo');
    const { mkdir } = await import('node:fs/promises');
    await mkdir(plain, { recursive: true });
    expect(mustErr(await ui.client.call('repos.open', { path: plain })).code).toBe(
      'NotARepository',
    );
    expect(mustErr(await ui.client.call('status.get', { repoId: 'unknown' })).code).toMatch(
      /NotFound|InvalidArgument/,
    );
  });

  it('a present index.lock makes writes fail with IndexLocked and change nothing', async () => {
    const ui = await open(
      scenarios['index-locked'](RepoFixture.in(iso)).files({ 'README.md': 'edited\n' }),
    );
    const before = await ui.state();
    const staged = mustErr(
      await ui.client.call('staging.stage', { repoId: ui.repoId, paths: 'all' }),
    );
    expect(staged.code).toBe('IndexLocked');
    const committed = mustErr(
      await ui.client.call('commit.create', { repoId: ui.repoId, message: 'x', allowEmpty: true }),
    );
    expect(committed.code).toBe('IndexLocked');
    expect(await ui.state()).toEqual(before);
    expect(must(await ui.client.call('undo.entries', { repoId: ui.repoId })).entries).toEqual([]);
    // Reads still work while the index is locked.
    expect(must(await ui.client.call('status.get', { repoId: ui.repoId })).entries).toHaveLength(1);
  });

  it('checkout: a clean tree (untracked files only) switches; a dirty tree is refused unless autostashed', async () => {
    const ui = await open(
      scenarios.basic(RepoFixture.in(iso)).files({ 'untracked note.txt': 'keep me\n' }),
    );
    const { client, repoId } = ui;
    // Untracked files do not block the checkout and survive it.
    must(await client.call('branch.checkout', { repoId, target: 'feature' }));
    expect(await ui.git(['symbolic-ref', 'HEAD'])).toBe('refs/heads/feature');
    expect(await ui.text('untracked note.txt')).toBe('keep me\n');

    // A tracked change: the default policy refuses and nothing moves.
    await writeFile(join(ui.repo.path, 'README.md'), 'local edit\n');
    const before = await ui.state();
    const refused = mustErr(await client.call('branch.checkout', { repoId, target: 'main' }));
    expect(refused.code).toBe('UnstagedChanges');
    expect(await ui.state()).toEqual(before);
    expect(must(await client.call('undo.entries', { repoId })).entries.map((e) => e.type)).toEqual([
      'branch.checkout',
    ]);

    // Autostash carries the change across; undo returns to the branch with the change.
    must(await client.call('branch.checkout', { repoId, target: 'main', policy: 'autostash' }));
    expect(await ui.git(['symbolic-ref', 'HEAD'])).toBe('refs/heads/main');
    expect(await ui.text('README.md')).toBe('local edit\n');
    must(await client.call('undo.undo', { repoId }));
    expect(await ui.state()).toEqual(before);
  });

  it('a declined commit hook answers HookRejected and leaves HEAD where it was', async () => {
    const ui = await open(
      scenarios['hooks-reject'](RepoFixture.in(iso)).files({ 'README.md': 'v2\n' }),
    );
    const head = await ui.git(['rev-parse', 'HEAD']);
    must(await ui.client.call('staging.stage', { repoId: ui.repoId, paths: 'all' }));
    const e = mustErr(await ui.client.call('commit.create', { repoId: ui.repoId, message: 'no' }));
    expect(e.code).toBe('HookRejected');
    expect(JSON.stringify(e.details)).toContain('rejected by hook');
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(head);
  });
});

describe('cancellation', () => {
  it('an aborted read answers Cancelled; the connection stays usable', async () => {
    const ui = await open(scenarios.basic(RepoFixture.in(iso)));
    const controller = new AbortController();
    const pending = ui.client.call(
      'commits.search',
      { repoId: ui.repoId, query: { refs: 'all' } },
      { signal: controller.signal },
    );
    controller.abort();
    expect(mustErr(await pending).code).toBe('Cancelled');
    expect(must(await ui.client.call('refs.list', { repoId: ui.repoId })).local).toHaveLength(2);
  });

  it('commands queued behind a running one are cancelled by signal and by commands.cancel', async () => {
    // A slow pre-commit hook keeps the write lock busy while the other commands queue.
    const ui = await open(
      RepoFixture.in(iso)
        .commit('a', { files: { 'README.md': 'hello\n' } })
        .hook('pre-commit', 'sleep 2', { exit: 0 })
        .files({ 'README.md': 'v2\n', 'other.txt': 'other\n' })
        .exec(['add', '--', 'README.md']),
    );
    const { client, repoId } = ui;
    const commit = client.call('commit.create', { repoId, message: 'slow' });
    await eventually(() => ui.events.some((e) => e.name === 'op.started'), { timeoutMs: 10_000 });

    const controller = new AbortController();
    const bySignal = client.call(
      'branch.create',
      { repoId, name: 'never-by-signal' },
      { signal: controller.signal },
    );
    const byCancel = client.call(
      'staging.stage',
      { repoId, paths: ['other.txt'] },
      { correlationId: 'queued-stage' },
    );
    controller.abort();
    // Let the second request reach the server before it is cancelled by id.
    await new Promise((r) => setTimeout(r, 100));
    must(await client.call('commands.cancel', { opId: 'queued-stage' }));

    expect(mustErr(await bySignal).code).toBe('Cancelled');
    expect(mustErr(await byCancel).code).toBe('Cancelled');
    const done = must(await commit);
    expect(await ui.git(['rev-parse', 'HEAD'])).toBe(done.value as string);
    expect(await ui.git(['branch', '--list', 'never-by-signal'])).toBe('');
    // other.txt was never staged.
    const status = must(await client.call('status.get', { repoId })).entries;
    expect(status.map((e) => [e.path, e.index])).toEqual([['other.txt', '?']]);
    const types = must(await client.call('undo.entries', { repoId })).entries.map((e) => e.type);
    expect(types).toEqual(['commit']);
  });
});
