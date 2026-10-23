import { beforeEach, describe, expect, it } from 'vitest';

import { LANE, sha } from '../data/demo';
import { headOf, laneCommits, maxCol } from '../model/graph';
import { takeAll } from '../model/merge';
import { ManualClock } from '../test/manualClock';

import { AppStore, snapshotOf, TOTAL_COMMITS } from './store';
import { WIP } from './types';

let clock: ManualClock;
let store: AppStore;
const st = () => store.getState();
const lastToast = () => st().toasts[st().toasts.length - 1];

beforeEach(() => {
  clock = new ManualClock();
  store = new AppStore(clock);
});

describe('store plumbing', () => {
  it('notifies subscribers and ignores null updates', () => {
    let n = 0;
    const off = store.subscribe(() => n++);
    store.set({ search: 'x' });
    store.set(() => null);
    off();
    store.set({ search: 'y' });
    expect(n).toBe(1);
  });

  it('snapshots are deep copies', () => {
    const snap = snapshotOf(st());
    expect(snap.commits).toEqual(st().commits);
    expect(snap.commits).not.toBe(st().commits);
  });

  it('toasts auto-dismiss, errors stay, at most four are kept', () => {
    store.toast('a');
    store.toast('boom', { kind: 'error' });
    clock.advance(5300);
    expect(st().toasts.map((t) => t.msg)).toEqual(['boom']);
    for (let i = 0; i < 6; i++) store.toast(`t${i}`);
    expect(st().toasts).toHaveLength(4);
    store.dismissToast(st().toasts[0]?.id ?? '');
    expect(st().toasts).toHaveLength(3);
  });
});

describe('undo / redo', () => {
  it('restores the repository and keeps UI state', () => {
    store.set({ search: 'keep' });
    store.stageAll();
    expect(st().wip.every((f) => f.st === 's')).toBe(true);
    store.undo();
    expect(st().wip.find((f) => f.p === 'src/palette/Palette.tsx')?.st).toBe('u');
    expect(st().search).toBe('keep');
    expect(lastToast()?.msg).toBe('Undone: stage all');
    store.redo();
    expect(st().wip.every((f) => f.st === 's')).toBe(true);
    expect(lastToast()?.msg).toBe('Redone: stage all');
  });

  it('reports when there is nothing to undo or redo', () => {
    store.undo();
    expect(lastToast()?.msg).toBe('Nothing to undo');
    store.redo();
    expect(lastToast()?.msg).toBe('Nothing to redo');
  });

  it('a new action clears the redo stack; history is capped at 60', () => {
    store.stageAll();
    store.undo();
    store.unstageAll();
    expect(st().fut).toHaveLength(0);
    for (let i = 0; i < 70; i++) store.stageAll();
    expect(st().hist).toHaveLength(60);
  });
});

describe('selection and navigation', () => {
  it('selects a commit with its first file and scrolls to it', () => {
    let scrolled = -1;
    let scrolledLane = -1;
    const off = store.registerView({
      scrollTo: (c, lane) => {
        scrolled = c;
        scrolledLane = lane;
      },
    });
    store.select('c24');
    expect(st().sel).toBe('c24');
    expect(st().selFile?.src).toBe('commit');
    expect(scrolled).toBe(24);
    expect(scrolledLane).toBe(LANE.main);
    off();
    store.select('c5');
    expect(scrolled).toBe(24);
    store.select('nope');
    expect(st().sel).toBe('c5');
  });

  it('selects working changes', () => {
    store.select('c24');
    store.selectWip();
    expect(st().sel).toBe(WIP);
    expect(st().selFile?.p).toBe('src/palette/rank.ts');
  });

  it('H/L walks a lane through time and steps onto working changes at the end', () => {
    store.select('c17');
    store.stepTime(true);
    expect(st().sel).toBe('c22');
    store.stepTime(true);
    expect(st().sel).toBe(WIP);
    store.stepTime(false);
    expect(st().sel).toBe('c22');
  });

  it('J/K moves to the nearest commit on the neighbouring visible lane', () => {
    store.select('c22');
    store.stepLane(true);
    expect(st().commits.find((c) => c.id === st().sel)?.lane).toBe(LANE.minimap);
    store.toggleHidden(LANE.oauth);
    store.stepLane(true);
    expect(st().commits.find((c) => c.id === st().sel)?.lane).toBe(LANE.crlf);
    store.stepLane(true);
    expect(st().commits.find((c) => c.id === st().sel)?.lane).toBe(LANE.crlf);
  });

  it('toggles line selection', () => {
    store.toggleLine('0:3');
    expect(st().selLines).toEqual({ '0:3': true });
    store.toggleLine('0:3');
    expect(st().selLines).toEqual({});
  });
});

describe('staging', () => {
  it('stages and unstages a file', () => {
    store.setStage('src/graph/lanes.ts', 's');
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('s');
    store.setStage('src/graph/lanes.ts', 'u');
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('u');
  });

  it('stages hunks: partial then full', () => {
    store.set({ selFile: { p: 'src/graph/lanes.ts', s: 'M', src: 'wip' } });
    store.stageHunk(0);
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('partial');
    store.stageHunk(1);
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('s');
    store.stageHunk(0);
    store.stageHunk(1);
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('u');
  });

  it('stages selected lines', () => {
    store.set({
      selFile: { p: 'src/graph/lanes.ts', s: 'M', src: 'wip' },
      selLines: { '0:2': true, '0:3': true },
    });
    store.stageLines();
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('partial');
    expect(st().selLines).toEqual({});
    expect(lastToast()?.msg).toBe('Staged 2 lines of lanes.ts');
  });

  it('discard asks first and is undoable', () => {
    store.discard('src/graph/lanes.ts');
    expect(st().confirm?.title).toBe('Discard changes to lanes.ts?');
    expect(st().wip).toHaveLength(6);
    store.runConfirm();
    expect(st().wip.some((f) => f.p === 'src/graph/lanes.ts')).toBe(false);
    store.undo();
    expect(st().wip.some((f) => f.p === 'src/graph/lanes.ts')).toBe(true);
  });
});

describe('commit', () => {
  it('needs something staged and a summary', () => {
    store.unstageAll();
    store.commit();
    expect(lastToast()?.msg).toContain('Nothing staged');
    store.stageAll();
    store.commit();
    expect(lastToast()?.msg).toBe('Write a summary first');
  });

  it('runs the pre-commit hook, which fails once, then commits on retry', () => {
    store.set({ summary: 'Palette ranking tweaks' });
    const before = st().commits.length;
    store.commit();
    expect(st().hook).toEqual({ running: true });
    clock.advance(1100);
    expect(st().hook).toEqual({ failed: true });
    store.retryHook();
    clock.advance(1100);
    expect(st().hook).toBeNull();
    expect(st().commits).toHaveLength(before + 1);
    const c = st().commits[st().commits.length - 1];
    expect(c?.msg).toBe('Palette ranking tweaks');
    expect(c?.lane).toBe(LANE.develop);
    expect(c?.files?.map((f) => f.p)).toEqual(['src/palette/rank.ts', 'package.json']);
    expect(st().wip.find((f) => f.p === 'src/palette/rank.ts')?.st).toBe('u');
    expect(st().wip.some((f) => f.p === 'package.json')).toBe(false);
    expect(st().lanes[LANE.develop]?.ahead).toBe(2);
    expect(st().summary).toBe('');
  });

  it('commits immediately with --no-verify and can push afterwards', () => {
    store.set({ summary: 'x', skipHooks: true });
    store.commit(true);
    expect(lastToast()?.kind).toBe('error');
    expect(lastToast()?.msg).toContain('Push rejected');
  });

  it('commit with --no-verify from the hook failure', () => {
    store.set({ summary: 'y' });
    store.commit();
    clock.advance(1100);
    store.commitWithoutHooks();
    expect(st().skipHooks).toBe(true);
    expect(st().commits[st().commits.length - 1]?.msg).toBe('y');
  });

  it('amends the head commit', () => {
    store.toggleAmend();
    expect(st().summary).toBe('Command palette fuzzy ranking');
    store.set({ summary: 'Fuzzy ranking v2', skipHooks: true });
    const n = st().commits.length;
    store.commit();
    expect(st().commits).toHaveLength(n);
    expect(headOf(st().commits, LANE.develop)?.msg).toBe('Fuzzy ranking v2');
    expect(lastToast()?.msg).toBe('Amended "Fuzzy ranking v2"');
    store.toggleAmend();
    store.toggleAmend();
    expect(st().amend).toBe(false);
    expect(st().summary).toBe('');
  });

  it('refuses while a rebase is in progress', () => {
    store.set({ rebase: { snap: snapshotOf(st()), pending: st().commits[0]!, resolved: false } });
    store.commit();
    expect(lastToast()?.msg).toBe('Finish or abort the rebase first');
  });
});

describe('remotes', () => {
  it('fetch shows progress then updates last fetch', () => {
    store.fetch();
    expect(st().op?.label).toBe('Fetching origin, upstream');
    clock.advance(800);
    expect(st().op?.pct).toBeGreaterThan(0);
    store.fetch();
    clock.advance(1000);
    expect(st().op).toBeNull();
    expect(st().lastFetch).toBe('just now');
  });

  it('operations can be cancelled', () => {
    store.fetch();
    store.cancelOp();
    clock.advance(5000);
    expect(st().op).toBeNull();
    expect(st().lastFetch).toBe('4 min ago');
  });

  it('pull brings in the remote commit and replays local work', () => {
    const local = laneCommits(st().commits, LANE.develop).filter((c) => c.col > 17);
    store.pull();
    clock.advance(1400);
    expect(st().lanes[LANE.develop]?.behind).toBe(0);
    const lane = laneCommits(st().commits, LANE.develop);
    const up = lane[lane.length - 1 - local.length];
    expect(up?.msg).toBe('Palette: recent commands section');
    expect(up?.parents).toEqual(['c17']);
    expect(lane[lane.length - 1]?.id).toBe('c22');
    store.pull();
    clock.advance(1000);
    expect(lastToast()?.msg).toBe('develop is already up to date');
  });

  it('push is rejected when behind, offering pull or force push', () => {
    store.push();
    const t = lastToast();
    expect(t?.kind).toBe('error');
    expect(t?.actions?.map((a) => a.label)).toEqual(['Pull (rebase)', 'Force push with lease…']);
    t?.actions?.[1]?.run();
    expect(st().modal).toBe('force');
    store.forcePush();
    clock.advance(1600);
    expect(st().lanes[LANE.develop]).toMatchObject({ ahead: 0, behind: 0, remote: 'c22' });
    t?.actions?.[0]?.run();
    expect(st().op?.label).toContain('Pulling develop');
  });

  it('push sends local commits when up to date', () => {
    store.pull();
    clock.advance(1400);
    store.push();
    clock.advance(1600);
    expect(st().lanes[LANE.develop]?.ahead).toBe(0);
    store.push();
    expect(lastToast()?.msg).toBe('develop is already pushed');
  });

  it('a branch without upstream asks where to push', () => {
    store.set({ head: LANE.crlf, wip: [] });
    store.push();
    expect(st().modal).toBe('pushUp');
    expect(st().newBranch).toBe('fix/crlf-diff');
    store.pushUpstream();
    clock.advance(1400);
    expect(st().lanes[LANE.crlf]?.up).toBe('origin/fix/crlf-diff');
  });

  it('pull mode menu', () => {
    store.setPullMode('rebase', 'Rebase');
    expect(st().pullMode).toBe('rebase');
    expect(lastToast()?.msg).toBe('Default pull: Rebase');
  });
});

describe('stash', () => {
  it('stashes and pops', () => {
    store.stash();
    expect(st().wip).toHaveLength(0);
    expect(st().stashes[0]?.msg).toBe('WIP on develop: Command palette fuzzy ranking');
    store.stash();
    expect(lastToast()?.msg).toBe('No local changes to stash');
    store.popTop();
    expect(st().wip).toHaveLength(6);
    expect(st().stashes).toHaveLength(3);
  });

  it('pop on an empty list and drop with confirmation', () => {
    store.set({ stashes: [] });
    store.pop(0);
    expect(lastToast()?.msg).toBe('No stashes');
    store.set({ stashes: [{ base: 'c1', msg: 'm', files: [] }] });
    store.dropStash(0);
    store.runConfirm();
    expect(st().stashes).toHaveLength(0);
  });
});

describe('branches', () => {
  it('checkout with local changes asks what to do', () => {
    store.checkout(LANE.main);
    expect(st().modal).toBe('checkout');
    store.doCheckout('bring');
    expect(st().head).toBe(LANE.main);
    expect(st().wip).toHaveLength(6);
  });

  it('checkout can stash the changes', () => {
    store.checkout(LANE.main);
    store.doCheckout('stash');
    expect(st().head).toBe(LANE.main);
    expect(st().wip).toHaveLength(0);
    expect(st().stashes).toHaveLength(4);
  });

  it('checkout of a clean tree is immediate; same branch is a no-op', () => {
    store.set({ wip: [] });
    store.checkout(LANE.develop);
    expect(st().hist).toHaveLength(0);
    store.checkout(LANE.main);
    expect(st().head).toBe(LANE.main);
  });

  it('creates a branch at the selected commit or HEAD', () => {
    store.newBranchHere();
    expect(st().branchAt).toBe('c22');
    store.set({ newBranch: '  ' });
    store.createBranch();
    expect(st().refs).toHaveLength(0);
    store.set({ newBranch: 'feature/x' });
    store.createBranch();
    expect(st().refs).toEqual([{ name: 'feature/x', at: 'c22' }]);
    store.select('c5');
    store.newBranchHere();
    expect(st().branchAt).toBe('c5');
  });

  it('merges one lane into another', () => {
    store.merge(LANE.minimap, LANE.develop);
    const m = st().commits[st().commits.length - 1];
    expect(m?.parents).toEqual(['c22', 'c23']);
    expect(m?.msg).toBe('Merge feature/graph-minimap into develop');
  });

  it('rebases a lane onto another', () => {
    store.rebaseOnto(LANE.minimap, LANE.main);
    const lane = laneCommits(st().commits, LANE.minimap);
    expect(lane[0]?.parents).toEqual(['c24']);
    expect(lane[0]?.col).toBeGreaterThan(26);
  });
});

describe('scripted conflict rebase', () => {
  const start = () => {
    store.rebaseOnto(LANE.crlf, LANE.main);
    clock.advance(1000);
  };

  it('stops on a conflict with the merge tool open', () => {
    start();
    expect(st().rebase?.resolved).toBe(false);
    expect(st().bottom).toBe('merge');
    expect(laneCommits(st().commits, LANE.crlf).map((c) => c.id)).toEqual(['c15', 'c21']);
    store.startConflictRebase();
    store.continueRebase();
    expect(lastToast()?.msg).toBe('Resolve src/diff/eol.ts before continuing');
  });

  it('resolve then continue replays the last commit', () => {
    start();
    store.markResolved();
    expect(lastToast()?.msg).toBe('Choose a side for every conflict first');
    store.set({ mc: takeAll('i') });
    store.markResolved();
    expect(st().rebase?.resolved).toBe(true);
    store.continueRebase();
    expect(st().rebase).toBeNull();
    expect(laneCommits(st().commits, LANE.crlf).map((c) => c.id)).toEqual(['c15', 'c21', 'c26']);
    expect(st().lanes[LANE.crlf]?.conflict).toBeNull();
    expect(st().sel).toBe('c26');
  });

  it('abort restores the branch exactly', () => {
    const before = laneCommits(st().commits, LANE.crlf);
    start();
    store.abortRebase();
    expect(st().rebase).toBeNull();
    expect(laneCommits(st().commits, LANE.crlf)).toEqual(before);
  });

  it('skip drops the conflicting commit', () => {
    start();
    store.skipRebase();
    expect(st().rebase).toBeNull();
    expect(st().lanes[LANE.crlf]?.ahead).toBe(2);
  });

  it('blocks checkout, pull and push meanwhile', () => {
    start();
    store.checkout(LANE.main);
    expect(lastToast()?.msg).toBe('Finish or abort the rebase first');
    store.pull();
    store.push();
    expect(st().op).toBeNull();
  });
});

describe('interactive rebase', () => {
  it('opens with every commit picked, applies the plan', () => {
    store.openInteractiveRebase(LANE.minimap, LANE.develop);
    expect(st().ir.map((r) => r.action)).toEqual(['pick', 'pick', 'pick', 'pick']);
    store.set({
      ir: st().ir.map((r, i) =>
        i === 1 ? { ...r, action: 'squash' } : i === 3 ? { ...r, action: 'drop' } : r,
      ),
    });
    store.runInteractiveRebase();
    const lane = laneCommits(st().commits, LANE.minimap);
    expect(lane.map((c) => c.msg)).toEqual([
      'Minimap: canvas activity strip + Minimap: click to jump',
      'Minimap: heat colouring by commit density',
    ]);
    expect(lane[0]?.parents).toEqual(['c22']);
    expect(st().modal).toBeNull();
  });
});

describe('commit actions', () => {
  it('cherry-picks onto HEAD', () => {
    store.cherryPick('c24');
    const c = st().commits[st().commits.length - 1];
    expect(c?.lane).toBe(LANE.develop);
    expect(c?.parents).toEqual(['c22']);
    expect(c?.msg).toBe('Update Electron to 38');
  });

  it('reverts after confirmation', () => {
    store.revert('c24');
    expect(st().confirm?.body).toContain(sha('c24', 40));
    store.runConfirm();
    expect(st().commits[st().commits.length - 1]?.msg).toBe('Revert "Update Electron to 38"');
  });

  it('drops a commit and relinks its children', () => {
    store.dropCommit('c21');
    store.runConfirm();
    expect(st().commits.some((c) => c.id === 'c21')).toBe(false);
    expect(st().commits.find((c) => c.id === 'c26')?.parents).toEqual(['c15']);
  });

  it('resets soft, mixed and hard', () => {
    store.openReset('c11');
    expect(store.resetLost(st().commits.find((c) => c.id === 'c11')).map((c) => c.id)).toEqual([
      'c17',
      'c22',
    ]);
    store.set({ resetMode: 'soft' });
    store.doReset();
    expect(headOf(st().commits, LANE.develop)?.id).toBe('c11');
    expect(st().wip.length).toBeGreaterThan(6);
    store.undo();
    store.openReset('c11');
    store.set({ resetMode: 'hard' });
    store.doReset();
    expect(st().wip).toHaveLength(0);
    expect(lastToast()?.msg).toContain('Hard reset develop');
  });

  it('copies a SHA', () => {
    store.copySha('c24');
    expect(lastToast()?.msg).toBe(`Copied ${sha('c24')}`);
  });
});

describe('pull requests and clone', () => {
  it('creates a draft PR', () => {
    store.openPullRequestForm(LANE.crlf, LANE.main);
    expect(st().prForm).toEqual({ src: LANE.crlf, dst: LANE.main, title: '', draft: true });
    store.createPullRequest();
    expect(st().lanes[LANE.crlf]?.pr).toBe(45);
    expect(lastToast()?.msg).toBe('Opened draft PR #45: fix/crlf-diff');
  });

  it('merging PR #42 warns about the failing check', () => {
    store.mergePullRequest();
    expect(st().confirm?.title).toContain('failing check');
    store.runConfirm();
    expect(st().commits[st().commits.length - 1]?.msg).toBe(
      'Merge feature/oauth-login into develop',
    );
  });

  it('validates the clone URL and reports progress', () => {
    store.openModal('clone');
    store.set((s) => ({ clone: { ...s.clone, url: 'not a url' } }));
    store.startClone();
    expect(lastToast()?.kind).toBe('error');
    store.set((s) => ({ clone: { ...s.clone, url: 'git@github.com:a/b.git' } }));
    store.startClone();
    clock.advance(1100);
    // Progress ticks every 80 ms over 2.2 s: the last tick before 1.1 s is at 1.04 s (47%).
    expect(st().clone.pct).toBe(47);
    clock.advance(1200);
    expect(st().clone.pct).toBeNull();
    expect(st().modal).toBeNull();
    store.set({ active: 1 });
    lastToast()?.actions?.[0]?.run();
    expect(st().active).toBe(0);
  });
});

describe('layout and palette', () => {
  it('tabs open and close, keeping one', () => {
    store.newTab();
    expect(st().tabs).toHaveLength(3);
    expect(st().active).toBe(2);
    store.closeTab(2);
    store.closeTab(1);
    store.closeTab(0);
    expect(st().tabs).toHaveLength(1);
  });

  it('cycles themes', () => {
    store.cycleTheme();
    expect(st().theme).toBe('light');
    store.cycleTheme();
    expect(st().theme).toBe('hc');
    store.cycleTheme();
    expect(st().theme).toBe('dark');
  });

  it('loads older commits up to the total', () => {
    store.set({ loaded: TOTAL_COMMITS - 100 });
    store.loadMore();
    expect(st().loaded).toBe(TOTAL_COMMITS);
  });

  it('hides and solos lanes', () => {
    store.set({ smart: true });
    store.toggleHidden(1);
    expect(st().hidden[1]).toBe(true);
    expect(st().smart).toBe(false);
    store.toggleSolo(2);
    expect(st().solo).toBe(2);
    store.toggleSolo(2);
    expect(st().solo).toBeNull();
  });

  it('closes menus and overlays', () => {
    store.set({ ctx: { x: 1, y: 1, id: 'c1' }, pullMenu: true });
    store.closeMenus();
    expect(st().ctx).toBeNull();
    expect(store.closeAllOverlays()).toBe(false);
    store.set({ palette: true });
    expect(store.closeAllOverlays()).toBe(true);
    expect(st().palette).toBe(false);
  });

  it('palette items run their command and close the palette', () => {
    store.openPalette();
    const items = store.paletteItems();
    expect(items.some((i) => i.label === 'Checkout main')).toBe(true);
    expect(items.some((i) => i.section === 'Files' && i.label === 'package.json')).toBe(true);
    const theme = items.find((i) => i.label === 'Theme: Light');
    if (theme) store.runPaletteItem(theme);
    expect(st().palette).toBe(false);
    expect(st().theme).toBe('light');
  });

  it('every palette command runs without throwing', () => {
    for (const it of store.paletteItems()) {
      expect(() => {
        it.run();
      }).not.toThrow();
      clock.advance(3000);
      store.closeAllOverlays();
    }
    expect(maxCol(st().commits)).toBeGreaterThanOrEqual(26);
  });

  it('dispose stops timers and listeners', () => {
    let n = 0;
    store.subscribe(() => n++);
    store.fetch();
    store.dispose();
    clock.advance(5000);
    expect(n).toBe(1);
  });
});
