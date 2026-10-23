// The store in the desktop app: real repositories through a (fake) bridge.
import { beforeEach, describe, expect, it } from 'vitest';

import { author } from '../data/demo';
import { FakeBridge, oid, settle, snapshot } from '../test/fakeBridge';
import { ManualClock } from '../test/manualClock';

import { AppStore } from './store';
import { WIP } from './types';

let clock: ManualClock;
let bridge: FakeBridge;
let store: AppStore;
const st = () => store.getState();
const lastToast = () => st().toasts[st().toasts.length - 1];

async function openShop(): Promise<void> {
  await store.openRepository('/home/ana/code/shop');
  await settle();
}

beforeEach(() => {
  clock = new ManualClock();
  bridge = new FakeBridge();
  store = new AppStore(clock, {}, bridge);
});

describe('startup and opening', () => {
  it('starts on a start tab and loads recent repositories', async () => {
    expect(store.hasBridge).toBe(true);
    expect(st().tabs).toEqual([{ id: 'start', name: 'New tab', kind: 'start' }]);
    expect(st().commits).toEqual([]);
    await store.start();
    expect(st().recents?.map((r) => r.name)).toEqual(['shop']);
  });

  it('opens repositories named on the command line', async () => {
    bridge.launch = ['/home/ana/code/shop'];
    await store.start();
    await settle();
    expect(st().tabs).toEqual([
      { id: 'repo:r1', name: 'shop', kind: 'repo', path: '/home/ana/code/shop', repoId: 'r1' },
    ]);
  });

  it('opening replaces the start tab and shows the snapshot', async () => {
    await openShop();
    expect(st().tabs).toHaveLength(1);
    expect(st().active).toBe(0);
    expect(store.real()).toEqual({ repoId: 'r1', path: '/home/ana/code/shop' });
    expect(st().commits.map((c) => c.msg)).toEqual([
      'Initial commit',
      'Add cart',
      'Topic work',
      'Fix totals',
    ]);
    expect(st().repo?.headName).toBe('main');
    expect(st().sel).toBe(WIP);
    expect(st().selFile).toEqual({ p: 'src/cart.ts', s: 'M', src: 'wip' });
    expect(st().diff?.data?.hunks).toHaveLength(1);
    expect(author('ana@example.dev').name).toBe('Ana Ruiz');
    // Commit sizes load in the background.
    expect(bridge.churn).toHaveBeenCalled();
    expect(st().commits.every((c) => c.churn !== undefined)).toBe(true);
  });

  it('opening the same folder again switches to its tab', async () => {
    await openShop();
    store.newTab();
    expect(st().tabs).toHaveLength(2);
    await store.openRepository('/home/ana/code/shop');
    expect(st().tabs).toHaveLength(2);
    expect(st().active).toBe(0);
    expect(bridge.open).toHaveBeenCalledTimes(1);
  });

  it('a folder that is not a repository shows an error', async () => {
    bridge.openResult = {
      ok: false,
      error: { code: 'NotARepository', message: 'Not a git repository' },
    };
    await store.openRepository('/tmp/nothing');
    expect(lastToast()).toMatchObject({
      kind: 'error',
      msg: 'Could not open /tmp/nothing',
      fix: 'Not a git repository',
    });
    expect(st().tabs[0]?.kind).toBe('start');
  });

  it('pick and drop open folders', async () => {
    await store.pickRepository();
    expect(bridge.pickFolder).toHaveBeenCalled();
    expect(st().tabs[0]?.repoId).toBe('r1');
    bridge.folder = null;
    await store.pickRepository();
    expect(bridge.open).toHaveBeenCalledTimes(1);
    await store.openDropped([new File([], 'other-repo')]);
    expect(bridge.open).toHaveBeenLastCalledWith('/dropped/other-repo');
  });

  it('the demo opens next to real repositories', async () => {
    await openShop();
    store.openDemo();
    expect(st().tabs.map((t) => t.id)).toEqual(['repo:r1', 'demo']);
    expect(store.real()).toBeNull();
    expect(st().commits).toHaveLength(27);
    store.activateTab(0);
    expect(st().commits).toHaveLength(4);
    store.openDemo();
    expect(st().active).toBe(1);
  });

  it('without a bridge, opening a folder explains the desktop app is needed', async () => {
    const browser = new AppStore(clock, {}, null);
    await browser.pickRepository();
    expect(browser.getState().toasts.at(-1)?.msg).toContain('desktop app');
    expect(await browser.openRepository('/x')).toBe(false);
  });
});

describe('tabs keep their own state', () => {
  it('switching saves and restores selection, message and filters', async () => {
    await openShop();
    store.set({ summary: 'half-written', search: 'cart' });
    store.openDemo();
    expect(st().summary).toBe('');
    expect(st().search).toBe('');
    store.set({ summary: 'demo text' });
    store.activateTab(0);
    expect(st().summary).toBe('half-written');
    expect(st().search).toBe('cart');
    store.activateTab(1);
    expect(st().summary).toBe('demo text');
  });

  it('closing a real tab closes the session; the last tab becomes a start tab', async () => {
    await openShop();
    store.openDemo();
    store.closeTab(0);
    expect(bridge.close).toHaveBeenCalledWith('r1');
    expect(st().tabs.map((t) => t.id)).toEqual(['demo']);
    expect(st().commits).toHaveLength(27);
    store.closeTab(0);
    expect(st().tabs[0]?.kind).toBe('start');
  });

  it('closing the active tab restores its neighbour', async () => {
    store.openDemo();
    await openShop();
    store.activateTab(0);
    store.closeTab(0);
    expect(st().tabs.map((t) => t.id)).toEqual(['repo:r1']);
    expect(st().commits).toHaveLength(4);
  });
});

describe('changes on disk', () => {
  it('refreshes the active repository once per burst of watcher events', async () => {
    await openShop();
    bridge.snap = snapshot({ wip: [] });
    bridge.emitChanged('r1');
    bridge.emitChanged('r1');
    clock.advance(300);
    await settle();
    expect(bridge.refresh).toHaveBeenCalledTimes(1);
    expect(st().wip).toEqual([]);
    expect(st().selFile).toBeNull();
  });

  it('a background tab refreshes when it is shown again', async () => {
    await openShop();
    store.openDemo();
    bridge.emitChanged('r1');
    clock.advance(300);
    expect(bridge.refresh).not.toHaveBeenCalled();
    store.activateTab(0);
    await settle();
    expect(bridge.refresh).toHaveBeenCalledTimes(1);
  });

  it('progress events update the running operation', async () => {
    await openShop();
    store.set({ op: { label: 'Fetching', pct: -1 } });
    bridge.emitProgress('r1', 'Receiving objects', 40);
    expect(st().op).toEqual({ label: 'Receiving objects', pct: 40 });
  });
});

describe('operations go through the core', () => {
  beforeEach(async () => {
    await openShop();
  });

  it('stage, unstage, stage all, discard', async () => {
    store.setStage('src/cart.ts', 's');
    store.setStage('README.md', 'u');
    store.stageAll();
    store.unstageAll();
    await settle();
    store.discard('src/cart.ts');
    store.runConfirm();
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'stage', paths: ['src/cart.ts'] },
      { type: 'unstage', paths: ['README.md'] },
      { type: 'stage', paths: 'all' },
      { type: 'unstage', paths: 'all' },
      { type: 'discard', paths: ['src/cart.ts'] },
    ]);
  });

  it('hunks and lines', async () => {
    store.stageHunk(0);
    store.set({ selLines: { '0:1': true, '0:2': true } });
    store.stageLines();
    store.selectFile({ p: 'README.md', s: 'M' }, 'wip', 'staged');
    store.stageHunk(0);
    store.discardHunk(0);
    store.runConfirm();
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'stageHunks', path: 'src/cart.ts', hunks: [{ hunk: 0 }] },
      { type: 'stageHunks', path: 'src/cart.ts', hunks: [{ hunk: 0, lines: [1, 2] }] },
      { type: 'unstageHunks', path: 'README.md', hunks: [{ hunk: 0 }] },
      { type: 'discardHunks', path: 'README.md', hunks: [{ hunk: 0 }] },
    ]);
  });

  it('commit sends summary and description, then clears the commit form', async () => {
    store.set({ summary: 'Fix tax', desc: 'Rounding was off.', skipHooks: true });
    store.commit();
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'commit', message: 'Fix tax\n\nRounding was off.', amend: false, noVerify: true },
    ]);
    expect(st().summary).toBe('');
    expect(lastToast()).toMatchObject({ msg: 'Committed "Fix tax"', undo: true });
  });

  it('commit failure keeps the message and shows the error', async () => {
    bridge.nextRun = {
      ok: false,
      error: { code: 'HookFailed', message: 'pre-commit hook failed' },
    };
    store.set({ summary: 'Fix tax' });
    store.commit();
    await settle();
    expect(st().summary).toBe('Fix tax');
    expect(lastToast()).toMatchObject({ kind: 'error', msg: 'pre-commit hook failed' });
  });

  it('commit and push', async () => {
    store.set({ summary: 'x' });
    store.commit(true);
    await settle();
    expect(bridge.ops.map((o) => o.type)).toEqual(['commit', 'push']);
  });

  it('undo and redo use the journal labels', async () => {
    bridge.snap = snapshot({
      journal: [
        { id: 'j1', label: 'Commit "Fix tax"', undone: false },
        { id: 'j2', label: 'Stage src/cart.ts', undone: true },
      ],
    });
    await store.refresh();
    expect(st().hist).toEqual([{ label: 'Commit "Fix tax"' }]);
    expect(st().fut).toEqual([{ label: 'Stage src/cart.ts' }]);
    store.undo();
    store.redo();
    await settle();
    expect(bridge.ops).toEqual([{ type: 'undo' }, { type: 'redo' }]);
  });

  it('fetch, pull (by mode) and push', async () => {
    store.fetch();
    await settle();
    expect(st().lastFetch).toBe('just now');
    store.setPullMode('rebase', 'Rebase');
    store.pull();
    store.push();
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'fetch' },
      { type: 'pull', mode: 'rebase' },
      { type: 'push', force: false },
    ]);
  });

  it('a rejected push offers pull and force push', async () => {
    bridge.nextRun = { ok: false, error: { code: 'PushRejected', message: 'non-fast-forward' } };
    store.push();
    await settle();
    const t = lastToast();
    expect(t).toMatchObject({ kind: 'error', fix: 'non-fast-forward' });
    t?.actions?.[1]?.run();
    store.forcePush();
    await settle();
    expect(bridge.ops.at(-1)).toEqual({ type: 'push', force: true });
  });

  it('a branch without upstream pushes to the chosen remote', async () => {
    bridge.snap = snapshot({ lanes: [{ ...snapshot().lanes[0]!, up: null }] });
    await store.refresh();
    store.push();
    expect(st().modal).toBe('pushUp');
    store.pushUpstream();
    await settle();
    expect(bridge.ops.at(-1)).toEqual({
      type: 'push',
      force: false,
      setUpstream: { remote: 'origin', branch: 'main' },
    });
  });

  it('pull without upstream explains', () => {
    store.set({ lanes: [{ ...st().lanes[0]!, up: null }] });
    store.pull();
    expect(lastToast()?.msg).toContain('no upstream');
  });

  it('checkout: remote lanes check out their local name; local changes ask first', async () => {
    store.checkout(1);
    expect(st().modal).toBe('checkout');
    store.doCheckout('bring');
    await settle();
    expect(bridge.ops.at(-1)).toEqual({ type: 'checkout', target: 'topic', policy: 'autostash' });
    store.checkout(1);
    store.doCheckout('stash');
    await settle();
    expect(bridge.ops.slice(-2)).toEqual([
      { type: 'stashPush' },
      { type: 'checkout', target: 'topic', policy: 'refuse' },
    ]);
    store.set({ wip: [] });
    store.checkout(1);
    await settle();
    expect(bridge.ops.at(-1)).toEqual({ type: 'checkout', target: 'topic', policy: 'refuse' });
  });

  it('merged-history rows cannot be checked out', () => {
    store.set({
      lanes: [
        ...st().lanes,
        {
          name: 'merged branches',
          color: '#777',
          up: null,
          remote: null,
          ahead: 0,
          behind: 0,
          kind: 'merged',
        },
      ],
    });
    store.checkout(2);
    expect(lastToast()?.msg).toContain('merged history');
  });

  it('merge and rebase only move the checked-out branch', async () => {
    store.merge(1, 0);
    store.rebaseOnto(0, 1);
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'merge', source: 'origin/topic' },
      { type: 'rebase', onto: 'origin/topic' },
    ]);
    store.merge(0, 1);
    expect(lastToast()?.msg).toContain('Check out origin/topic first');
    store.rebaseOnto(1, 0);
    expect(lastToast()?.msg).toContain('Check out origin/topic first');
  });

  it('conflicts after an operation are reported; continue, skip and abort', async () => {
    bridge.nextRun = {
      ok: true,
      value: {
        message: '',
        warnings: ['Auto-merging src/cart.ts'],
        conflicts: true,
        snapshot: snapshot({ operation: { kind: 'merge' }, conflicted: ['src/cart.ts'] }),
      },
    };
    store.merge(1, 0);
    await settle();
    expect(st().repo?.operation.kind).toBe('merge');
    expect(st().toasts.some((t) => t.msg.startsWith('Stopped on conflicts'))).toBe(true);
    expect(lastToast()?.msg).toBe('Auto-merging src/cart.ts');
    store.continueRebase();
    store.skipRebase();
    store.abortRebase();
    await settle();
    expect(bridge.ops.slice(-3)).toEqual([
      { type: 'continue' },
      { type: 'skip' },
      { type: 'abort' },
    ]);
  });

  it('commit actions: cherry-pick, revert, reset, detached checkout', async () => {
    store.cherryPick(oid(3));
    store.revert(oid(2));
    store.runConfirm();
    store.openReset(oid(2));
    store.set({ resetMode: 'hard' });
    store.doReset();
    store.checkoutCommit(oid(1));
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'cherryPick', oid: oid(3) },
      { type: 'revert', oid: oid(2) },
      { type: 'reset', oid: oid(2), mode: 'hard' },
      { type: 'checkout', target: oid(1), detach: true },
    ]);
  });

  it('branches: create at a commit, delete with confirmation', async () => {
    store.openBranchAt(oid(2));
    store.set({ newBranch: 'feature/tax' });
    store.createBranch();
    store.deleteBranch('old');
    store.runConfirm();
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'createBranch', name: 'feature/tax', at: oid(2), checkout: false },
      { type: 'deleteBranch', name: 'old', force: true },
    ]);
  });

  it('stashes: push, pop, drop', async () => {
    store.stash();
    store.pop(0);
    store.dropStash(0);
    store.runConfirm();
    await settle();
    expect(bridge.ops).toEqual([
      { type: 'stashPush' },
      { type: 'stashPop', index: 0 },
      { type: 'stashDrop', index: 0 },
    ]);
  });

  it('not-yet-connected features say so', () => {
    store.openInteractiveRebase(0, 1);
    expect(st().modal).toBeNull();
    expect(lastToast()?.msg).toContain("isn't connected");
    store.dropCommit(oid(2));
    store.openPullRequestForm(0);
    store.set({ clone: { ...st().clone, url: 'https://example.com/a.git' } });
    store.startClone();
    expect(
      st().toasts.filter((t) => t.msg.includes("isn't connected")).length,
    ).toBeGreaterThanOrEqual(3);
  });
});

describe('selection, details and diffs', () => {
  beforeEach(async () => {
    await openShop();
  });

  it('selecting a commit loads its details and the first file diff', async () => {
    store.select(oid(4));
    await settle();
    expect(bridge.details).toHaveBeenCalledWith('r1', oid(4));
    const c = st().commits.find((x) => x.id === oid(4));
    expect(c).toMatchObject({
      body: 'Body text',
      signed: true,
      co: ['kenji@example.dev'],
      churn: { add: 12, del: 3, files: 1 },
    });
    expect(st().selFile).toEqual({ p: 'src/cart.ts', s: 'M', src: 'commit' });
    expect(bridge.diff).toHaveBeenLastCalledWith(
      'r1',
      { kind: 'commit', oid: oid(4) },
      'src/cart.ts',
    );
    // Selecting again uses the loaded details.
    store.selectWip();
    store.select(oid(4));
    await settle();
    expect(bridge.details).toHaveBeenCalledTimes(1);
  });

  it('staged files show the staged side', async () => {
    store.selectFile({ p: 'README.md', s: 'M' }, 'wip', 'staged');
    await settle();
    expect(bridge.diff).toHaveBeenLastCalledWith('r1', { kind: 'staged' }, 'README.md');
  });

  it('a failed diff shows its error', async () => {
    bridge.diff.mockResolvedValueOnce({ ok: false, error: { code: 'Io', message: 'disk error' } });
    store.selectFile({ p: 'src/cart.ts', s: 'M' }, 'wip');
    await settle();
    expect(st().diff).toMatchObject({ loading: false, error: 'disk error' });
  });

  it('load older asks for more commits; a complete history says so', async () => {
    store.loadMore();
    expect(lastToast()?.msg).toBe('The whole history is already loaded');
    bridge.snap = snapshot({ complete: false });
    await store.refresh();
    store.loadMore();
    await settle();
    expect(bridge.refresh).toHaveBeenLastCalledWith('r1', 1004);
  });

  it('credential prompts open a dialog and answers go back to git', async () => {
    bridge.emitCredential({
      requestId: 'q1',
      kind: 'password',
      prompt: 'Password for https://ana@host',
    });
    expect(st().modal).toBe('credential');
    await store.respondCredential({ username: 'ana', password: 's3cret', remember: 'never' });
    expect(bridge.respondCredential).toHaveBeenCalledWith('q1', {
      username: 'ana',
      password: 's3cret',
      remember: 'never',
    });
    expect(st().modal).toBeNull();
    bridge.emitCredential({ requestId: 'q2', kind: 'passphrase', prompt: 'Passphrase' });
    store.closeAllOverlays();
    await settle();
    expect(bridge.respondCredential).toHaveBeenLastCalledWith('q2', null);
  });

  it('the terminal opens in the repository folder', async () => {
    store.openTerminal();
    await settle();
    expect(bridge.openTerminal).toHaveBeenCalledWith('/home/ana/code/shop');
    expect(lastToast()?.msg).toContain('/home/ana/code/shop');
  });

  it('the palette lists real branches and open repositories, without demo scripts', () => {
    const labels = store.paletteItems().map((i) => i.label);
    expect(labels).toContain('Checkout main');
    expect(labels).toContain('shop');
    expect(labels).toContain('Open repository…');
    expect(labels).not.toContain('Rebase fix/crlf-diff onto main');
  });
});
