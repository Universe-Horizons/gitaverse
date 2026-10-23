// Application store. Holds the repository view model and UI state, and implements every user
// action of the prototype. Git operations run against the in-memory demo repository; each one
// that changes the repository records a snapshot so Undo/Redo can restore it.
import { diffFor, filesFor, LANE, LANES, makeCommits, sha, STASH0, WIP0 } from '../data/demo';
import { headOf, laneCommits, maxCol, visibleLanes } from '../model/graph';
import { NO_CHOICES } from '../model/merge';
import { planRebase, replayLane } from '../model/rebase';

import { type Clock, browserClock } from './clock';
import {
  type AppState,
  type Confirm,
  type HistoryEntry,
  type Modal,
  type ResetMode,
  type Snapshot,
  type ToastOptions,
  WIP,
} from './types';

import type { Commit, FileChange, WipFile } from '../model/types';

type Patch = Partial<AppState>;
type Updater = Patch | ((s: AppState) => Patch | null);

const HISTORY_LIMIT = 60;
const TOAST_MS = 5200;
const MAX_TOASTS = 4;
export const TOTAL_COMMITS = 48213;

const fileName = (p: string): string => p.split('/').pop() ?? p;

export function initialState(): AppState {
  return {
    tabs: [
      { name: 'git-averse-demo', kind: 'repo' },
      { name: 'linux', kind: 'loading' },
    ],
    active: 0,
    theme: 'dark',
    commits: makeCommits(),
    lanes: LANES.map((l) => ({ ...l })),
    head: LANE.develop,
    sel: WIP,
    hoverLane: null,
    hoverNode: null,
    hidden: {},
    solo: null,
    smart: false,
    wip: WIP0.map((f) => ({ ...f })),
    stashes: STASH0.map((s) => ({ ...s })),
    refs: [],
    selFile: { p: 'src/palette/rank.ts', s: 'M', src: 'wip' },
    diffMode: 'unified',
    ws: false,
    selLines: {},
    hunkStaged: { 'src/palette/rank.ts': { 1: true } },
    summary: '',
    desc: '',
    amend: false,
    skipHooks: false,
    hook: null,
    hookFailedOnce: false,
    rebase: null,
    mc: NO_CHOICES,
    showBase: false,
    bottom: 'diff',
    rp: 'auto',
    modal: null,
    confirm: null,
    palette: false,
    pq: '',
    pIdx: 0,
    ctx: null,
    toasts: [],
    hist: [],
    fut: [],
    op: null,
    lastFetch: '4 min ago',
    search: '',
    ir: [],
    irFocus: 0,
    irLane: LANE.minimap,
    irOnto: LANE.develop,
    drop: null,
    dragOver: null,
    pullMenu: false,
    pullMode: 'ff',
    leftOpen: true,
    rightOpen: true,
    collapsed: { Submodules: true, Worktrees: true },
    filter: '',
    listTree: false,
    clone: {
      url: 'https://github.com/git-averse/git-averse-demo.git',
      dest: '~/code/git-averse-demo',
      depth: false,
      single: false,
      blobless: true,
      sparse: false,
      pct: null,
    },
    resetMode: 'mixed',
    resetTarget: null,
    prForm: { src: LANE.oauth, dst: LANE.develop, title: '', draft: true },
    newBranch: '',
    branchAt: null,
    coTarget: null,
    loaded: 2000,
    startQ: '',
    zoom: 1,
    sizeBy: 'lines',
  };
}

export function snapshotOf(s: AppState): Snapshot {
  // structuredClone keeps the snapshot independent of later edits; all fields are plain data.
  return structuredClone({
    commits: s.commits,
    lanes: s.lanes,
    wip: s.wip,
    stashes: s.stashes,
    refs: s.refs,
    rebase: s.rebase,
    head: s.head,
    hunkStaged: s.hunkStaged,
    mc: s.mc,
    bottom: s.bottom,
    sel: s.sel,
  });
}

/** Hooks the views register so actions can scroll or focus them. */
export interface ViewHooks {
  /** Scrolls the graph to a column (time) and a lane. */
  scrollTo?: (col: number, lane: number) => void;
  focusSearch?: () => void;
}

export interface PaletteItem {
  readonly section: string;
  readonly label: string;
  readonly keys: string;
  readonly run: () => void;
}

export class AppStore {
  private state: AppState;
  private readonly listeners = new Set<() => void>();
  private seq = 0;
  private opTimer: unknown = null;
  private cloneTimer: unknown = null;
  private view: ViewHooks = {};

  constructor(
    private readonly clock: Clock = browserClock,
    initial: Partial<AppState> = {},
  ) {
    this.state = { ...initialState(), ...initial };
  }

  // ---------------------------------------------------------------- store plumbing

  getState = (): AppState => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  set = (update: Updater): void => {
    const patch = typeof update === 'function' ? update(this.state) : update;
    if (!patch) return;
    this.state = { ...this.state, ...patch };
    for (const l of this.listeners) l();
  };

  private newId(): string {
    this.seq += 1;
    return `n${this.clock.now().toString(36)}${this.seq.toString(36)}`;
  }

  /** Applies a repository change and records it for Undo. */
  private mut(label: string, fn: (s: AppState) => Patch | null): boolean {
    const s = this.state;
    const r = fn(s);
    if (!r) return false;
    const entry: HistoryEntry = { label, snap: snapshotOf(s) };
    this.set({ hist: [...s.hist, entry].slice(-HISTORY_LIMIT), fut: [], ...r });
    return true;
  }

  toast = (msg: string, o: ToastOptions = {}): void => {
    const id = `t${++this.seq}`;
    const { ms, ...rest } = o;
    this.set((s) => ({ toasts: [...s.toasts, { id, msg, ...rest }].slice(-MAX_TOASTS) }));
    if (o.kind !== 'error') {
      this.clock.setTimeout(() => {
        this.dismissToast(id);
      }, ms ?? TOAST_MS);
    }
  };

  dismissToast = (id: string): void => {
    this.set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) }));
  };

  /** Simulated long-running operation with progress in the status bar. */
  private runOp(label: string, ms: number, done: () => void): void {
    this.clock.clearInterval(this.opTimer);
    const t0 = this.clock.now();
    this.set({ op: { label, pct: 0 } });
    this.opTimer = this.clock.setInterval(() => {
      const p = Math.min(100, Math.round(((this.clock.now() - t0) / ms) * 100));
      if (p >= 100) {
        this.clock.clearInterval(this.opTimer);
        this.set({ op: null });
        done();
      } else this.set({ op: { label, pct: p } });
    }, 80);
  }

  cancelOp = (): void => {
    this.clock.clearInterval(this.opTimer);
    this.set({ op: null });
    this.toast('Operation cancelled — nothing changed', { icon: 'block' });
  };

  /** Lets the graph view receive scroll and focus requests; returns the unregister function. */
  registerView = (hooks: ViewHooks): (() => void) => {
    this.view = hooks;
    return () => {
      if (this.view === hooks) this.view = {};
    };
  };

  focusSearch = (): void => {
    this.view.focusSearch?.();
  };

  private scrollTo(col: number, lane: number): void {
    this.view.scrollTo?.(col, lane);
  }

  private headLane(): number {
    return this.state.rebase ? LANE.crlf : this.state.head;
  }

  // ---------------------------------------------------------------- undo / redo

  undo = (): void => {
    const s = this.state;
    const e = s.hist[s.hist.length - 1];
    if (!e) {
      this.toast('Nothing to undo');
      return;
    }
    this.set({
      ...e.snap,
      hist: s.hist.slice(0, -1),
      fut: [...s.fut, { label: e.label, snap: snapshotOf(s) }],
    });
    this.toast(`Undone: ${e.label}`, { icon: 'undo' });
  };

  redo = (): void => {
    const s = this.state;
    const e = s.fut[s.fut.length - 1];
    if (!e) {
      this.toast('Nothing to redo');
      return;
    }
    this.set({
      ...e.snap,
      fut: s.fut.slice(0, -1),
      hist: [...s.hist, { label: e.label, snap: snapshotOf(s) }],
    });
    this.toast(`Redone: ${e.label}`, { icon: 'redo' });
  };

  // ---------------------------------------------------------------- selection

  select = (id: string): void => {
    const c = this.state.commits.find((x) => x.id === id);
    if (!c) return;
    const f = filesFor(c)[0];
    this.set({
      sel: id,
      rp: 'auto',
      selFile: f ? { p: f.p, s: f.s, src: 'commit' } : null,
      bottom: 'diff',
      selLines: {},
    });
    this.scrollTo(c.col, c.lane);
  };

  selectWip = (): void => {
    const s = this.state;
    const f = s.rebase ? undefined : s.wip[0];
    this.set({
      sel: WIP,
      rp: 'auto',
      selFile: f ? { p: f.p, s: f.s, src: 'wip' } : null,
      bottom: s.rebase ? 'merge' : 'diff',
      selLines: {},
    });
    this.scrollTo(maxCol(s.commits) + 1, this.headLane());
  };

  selectFile = (f: FileChange, src: 'wip' | 'commit'): void => {
    this.set({ selFile: { p: f.p, s: f.s, src }, bottom: 'diff', selLines: {} });
  };

  toggleLine = (key: string): void => {
    this.set((s) => {
      if (!s.selLines[key]) return { selLines: { ...s.selLines, [key]: true } };
      return {
        selLines: Object.fromEntries(Object.entries(s.selLines).filter(([k]) => k !== key)),
      };
    });
  };

  // ---------------------------------------------------------------- staging

  setStage = (p: string, st: 's' | 'u'): void => {
    this.mut(`${st === 's' ? 'stage' : 'unstage'} ${fileName(p)}`, (s) => ({
      wip: s.wip.map((f) => (f.p === p ? { ...f, st } : f)),
      hunkStaged: { ...s.hunkStaged, [p]: st === 's' ? { 0: true, 1: true } : {} },
    }));
  };

  stageAll = (): void => {
    this.mut('stage all', (s) => ({ wip: s.wip.map((f) => ({ ...f, st: 's' as const })) }));
  };

  unstageAll = (): void => {
    this.mut('unstage all', (s) => ({
      wip: s.wip.map((f) => ({ ...f, st: 'u' as const })),
      hunkStaged: {},
    }));
  };

  discard = (p: string): void => {
    const name = fileName(p);
    this.set({
      confirm: {
        title: `Discard changes to ${name}?`,
        body: `The working-copy changes in ${p} will be thrown away. You can bring them back with Undo (Ctrl+Z) until you close this repository.`,
        label: 'Discard changes',
        danger: true,
        run: () => {
          this.mut(`discard ${name}`, (s) => ({
            wip: s.wip.filter((f) => f.p !== p),
            selFile: null,
          }));
          this.toast(`Discarded changes to ${name}`, { undo: true });
        },
      },
    });
  };

  stageHunk = (hi: number): void => {
    const s = this.state;
    const f = s.selFile;
    if (!f) return;
    const cur: Record<number, boolean> = { ...(s.hunkStaged[f.p] ?? {}) };
    cur[hi] = !cur[hi];
    const n = Object.values(cur).filter(Boolean).length;
    const total = diffFor(f.p, f.s).length;
    const st: WipFile['st'] = n === 0 ? 'u' : n >= total ? 's' : 'partial';
    this.mut(`${cur[hi] ? 'stage' : 'unstage'} hunk`, (s2) => ({
      hunkStaged: { ...s2.hunkStaged, [f.p]: cur },
      wip: s2.wip.map((w) => (w.p === f.p ? { ...w, st } : w)),
    }));
  };

  stageLines = (): void => {
    const s = this.state;
    const f = s.selFile;
    if (!f) return;
    const n = Object.keys(s.selLines).length;
    this.mut(`stage ${n} lines`, (s2) => ({
      selLines: {},
      wip: s2.wip.map((w) => (w.p === f.p && w.st === 'u' ? { ...w, st: 'partial' as const } : w)),
    }));
    this.toast(`Staged ${n} lines of ${fileName(f.p)}`, { undo: true });
  };

  // ---------------------------------------------------------------- commit

  commit = (andPush = false): void => {
    const s = this.state;
    if (s.rebase) {
      this.toast('Finish or abort the rebase first');
      return;
    }
    const staged = s.wip.filter((f) => f.st !== 'u');
    if (!staged.length && !s.amend) {
      this.toast('Nothing staged — press S on a file or Ctrl+Shift+Enter to stage all and commit');
      return;
    }
    if (!s.summary.trim()) {
      this.toast('Write a summary first');
      return;
    }
    if (!s.skipHooks) {
      // The demo's pre-commit hook fails once (lint error) so the failure state can be seen.
      this.set({ hook: { running: true } });
      this.clock.setTimeout(() => {
        if (!this.state.hookFailedOnce) this.set({ hook: { failed: true }, hookFailedOnce: true });
        else {
          this.set({ hook: null });
          this.doCommit(andPush);
        }
      }, 1100);
      return;
    }
    this.doCommit(andPush);
  };

  doCommit = (andPush = false): void => {
    const s0 = this.state;
    const msg = s0.summary.trim();
    const amended = s0.amend;
    this.mut(`commit "${msg}"`, (s) => {
      const h = headOf(s.commits, s.head);
      const files: FileChange[] = s.wip
        .filter((f) => f.st !== 'u')
        .map((f) => ({ p: f.p, s: f.s }));
      const commits: Commit[] =
        s.amend && h
          ? s.commits.map((c) =>
              c.id === h.id ? { ...c, msg, body: s.desc, files: [...filesFor(c), ...files] } : c,
            )
          : [
              ...s.commits,
              {
                id: this.newId(),
                lane: s.head,
                parents: h ? [h.id] : [],
                msg,
                body: s.desc,
                author: 'AR',
                col: maxCol(s.commits) + 1,
                ts: this.clock.now(),
                tags: [],
                co: [],
                files,
              },
            ];
      return {
        commits,
        wip: s.wip
          .filter((f) => f.st === 'u' || f.st === 'partial')
          .map((f) => ({ ...f, st: 'u' as const })),
        hunkStaged: {},
        summary: '',
        desc: '',
        amend: false,
        hook: null,
        lanes: s.lanes.map((l, i) => (i === s.head && !s.amend ? { ...l, ahead: l.ahead + 1 } : l)),
      };
    });
    this.toast(`${amended ? 'Amended' : 'Committed'} "${msg}"`, {
      undo: true,
      icon: 'check_circle',
    });
    if (andPush) this.push();
  };

  retryHook = (): void => {
    this.set({ hook: null });
    this.commit(false);
  };

  commitWithoutHooks = (): void => {
    this.set({ hook: null, skipHooks: true });
    this.doCommit(false);
  };

  toggleAmend = (): void => {
    const s = this.state;
    const h = headOf(s.commits, s.head);
    this.set({ amend: !s.amend, summary: !s.amend && h ? h.msg : '' });
  };

  // ---------------------------------------------------------------- remotes

  fetch = (): void => {
    if (this.state.op) return;
    this.runOp('Fetching origin, upstream', 1600, () => {
      this.set({ lastFetch: 'just now' });
    });
  };

  pull = (): void => {
    const s = this.state;
    const L = s.lanes[s.head];
    if (!L) return;
    if (s.rebase) {
      this.toast('Finish or abort the rebase first');
      return;
    }
    if (!L.behind) {
      this.runOp(`Pulling ${L.name}`, 900, () => {
        this.toast(`${L.name} is already up to date`, { icon: 'check_circle' });
      });
      return;
    }
    const mode = s.pullMode;
    this.runOp(`Pulling ${L.name} from origin`, 1300, () => {
      this.mut(`pull ${L.name}`, (s2) => {
        const li = s2.head;
        const lane = s2.lanes[li];
        const rem = s2.commits.find((c) => c.id === lane?.remote);
        if (!lane || !rem) return null;
        const local = laneCommits(s2.commits, li).filter((c) => c.col > rem.col);
        let mx = maxCol(s2.commits);
        const up: Commit = {
          id: this.newId(),
          lane: li,
          parents: [rem.id],
          msg: 'Palette: recent commands section',
          author: 'PN',
          col: ++mx,
          ts: this.clock.now() - 36e5,
          tags: [],
          co: [],
          body: '',
        };
        let prev = up.id;
        const moved = local.map((c) => {
          const n = { ...c, parents: [prev], col: ++mx };
          prev = c.id;
          return n;
        });
        const ids = new Set(local.map((c) => c.id));
        return {
          commits: [...s2.commits.filter((c) => !ids.has(c.id)), up, ...moved],
          lanes: s2.lanes.map((l, i) => (i === li ? { ...l, behind: 0, remote: up.id } : l)),
        };
      });
      this.toast(
        `Pulled 1 commit · rebased ${L.ahead} local commit (${mode === 'rebase' ? 'rebase' : 'fast-forward if possible'})`,
        { undo: true, icon: 'south' },
      );
    });
  };

  push = (): void => {
    const s = this.state;
    const L = s.lanes[s.head];
    if (!L) return;
    if (s.rebase) {
      this.toast('Finish or abort the rebase first');
      return;
    }
    if (!L.up) {
      this.set({ modal: 'pushUp', newBranch: L.name });
      return;
    }
    if (L.behind) {
      this.toast(`Push rejected — origin/${L.name} has ${L.behind} commit you don't have.`, {
        kind: 'error',
        icon: 'error',
        fix: 'Pull first, or force push with lease if you rewrote history on purpose.',
        actions: [
          {
            label: 'Pull (rebase)',
            run: () => {
              this.pull();
            },
          },
          {
            label: 'Force push with lease…',
            run: () => {
              this.set({ modal: 'force' });
            },
          },
        ],
      });
      return;
    }
    if (!L.ahead) {
      this.toast(`${L.name} is already pushed`);
      return;
    }
    this.runOp(`Pushing ${L.name} → origin · writing objects`, 1500, () => {
      this.mut(`push ${L.name}`, (s2) => ({
        lanes: s2.lanes.map((l, i) =>
          i === s2.head ? { ...l, ahead: 0, remote: headOf(s2.commits, i)?.id ?? l.remote } : l,
        ),
      }));
      this.toast(`Pushed ${L.name} to origin`, { icon: 'cloud_done' });
    });
  };

  forcePush = (): void => {
    const L = this.state.lanes[this.state.head];
    if (!L) return;
    this.set({ modal: null });
    this.runOp(`Force pushing ${L.name} (with lease)`, 1500, () => {
      this.mut(`force push ${L.name}`, (s2) => ({
        lanes: s2.lanes.map((l, i) =>
          i === s2.head
            ? { ...l, ahead: 0, behind: 0, remote: headOf(s2.commits, i)?.id ?? l.remote }
            : l,
        ),
      }));
      this.toast(`Force-pushed ${L.name} with lease — origin matched what you last fetched`, {
        icon: 'cloud_done',
      });
    });
  };

  pushUpstream = (): void => {
    const name = this.state.newBranch.trim();
    if (!name) return;
    this.set({ modal: null });
    this.runOp(`Pushing ${name} → origin (new branch)`, 1300, () => {
      this.mut(`push ${name}`, (s2) => ({
        lanes: s2.lanes.map((l, i) =>
          i === s2.head
            ? {
                ...l,
                up: `origin/${name}`,
                ahead: 0,
                remote: headOf(s2.commits, i)?.id ?? l.remote,
              }
            : l,
        ),
      }));
      this.toast(`Created origin/${name} and set it as upstream`, { icon: 'cloud_done' });
    });
  };

  // ---------------------------------------------------------------- stash

  stash = (): void => {
    const s = this.state;
    if (!s.wip.length) {
      this.toast('No local changes to stash');
      return;
    }
    const h = headOf(s.commits, s.head);
    if (!h) return;
    const n = s.wip.length;
    this.mut('stash changes', (s2) => ({
      stashes: [
        { base: h.id, msg: `WIP on ${s2.lanes[s2.head]?.name ?? ''}: ${h.msg}`, files: s2.wip },
        ...s2.stashes,
      ],
      wip: [],
      selFile: null,
    }));
    this.toast(`Stashed ${n} files`, { undo: true, icon: 'inventory_2' });
  };

  pop = (i: number): void => {
    const st = this.state.stashes[i];
    if (!st) {
      this.toast('No stashes');
      return;
    }
    this.mut('pop stash', (s2) => ({
      stashes: s2.stashes.filter((_x, k) => k !== i),
      wip: [...s2.wip, ...st.files.filter((f) => !s2.wip.some((w) => w.p === f.p))],
    }));
    this.toast(`Popped "${st.msg}"`, { undo: true, icon: 'unarchive' });
  };

  popTop = (): void => {
    this.pop(0);
  };

  dropStash = (i: number): void => {
    const st = this.state.stashes[i];
    if (!st) return;
    this.confirm({
      title: 'Drop stash?',
      body: `"${st.msg}" will be deleted. Undo (Ctrl+Z) brings it back during this session.`,
      label: 'Drop stash',
      danger: true,
      run: () => {
        this.mut('drop stash', (s) => ({ stashes: s.stashes.filter((_x, k) => k !== i) }));
        this.toast('Dropped stash', { undo: true });
      },
    });
  };

  // ---------------------------------------------------------------- branches

  checkout = (li: number): void => {
    const s = this.state;
    if (s.rebase) {
      this.toast('Finish or abort the rebase first');
      return;
    }
    if (li === s.head) return;
    if (s.wip.length) {
      this.set({ modal: 'checkout', coTarget: li });
      return;
    }
    const name = s.lanes[li]?.name ?? '';
    this.mut(`checkout ${name}`, () => ({ head: li }));
    this.toast(`Checked out ${name}`, { undo: true, icon: 'fork_right' });
  };

  doCheckout = (mode: 'stash' | 'bring'): void => {
    const li = this.state.coTarget;
    if (li === null) return;
    const name = this.state.lanes[li]?.name ?? '';
    this.set({ modal: null });
    if (mode === 'stash') this.stash();
    this.mut(`checkout ${name}`, () => ({ head: li }));
    this.toast(
      `Checked out ${name}${mode === 'stash' ? ' · changes stashed' : ' · changes brought along'}`,
      {
        undo: true,
        icon: 'fork_right',
      },
    );
  };

  createBranch = (): void => {
    const s = this.state;
    const name = s.newBranch.trim();
    const at = s.branchAt;
    if (!name || at === null) return;
    this.set({ modal: null });
    this.mut(`create branch ${name}`, (s2) => ({ refs: [...s2.refs, { name, at }] }));
    this.toast(`Created ${name} at ${sha(at)}`, { undo: true, icon: 'fork_right' });
  };

  newBranchHere = (): void => {
    const s = this.state;
    const at = s.sel === WIP ? (headOf(s.commits, s.head)?.id ?? null) : s.sel;
    this.set({ modal: 'branch', newBranch: '', branchAt: at });
  };

  openBranchAt = (id: string): void => {
    this.set({ modal: 'branch', newBranch: '', branchAt: id });
  };

  merge = (src: number, dst: number): void => {
    const s = this.state;
    const a = headOf(s.commits, dst);
    const b = headOf(s.commits, src);
    const srcName = s.lanes[src]?.name ?? '';
    const dstName = s.lanes[dst]?.name ?? '';
    if (!a || !b) return;
    this.mut(`merge ${srcName} into ${dstName}`, (s2) => ({
      commits: [
        ...s2.commits,
        {
          id: this.newId(),
          lane: dst,
          parents: [a.id, b.id],
          msg: `Merge ${srcName} into ${dstName}`,
          author: 'AR',
          col: maxCol(s2.commits) + 1,
          ts: this.clock.now(),
          tags: [],
          co: [],
          body: '',
        },
      ],
    }));
    this.toast(`Merged ${srcName} into ${dstName}`, { undo: true, icon: 'call_merge' });
  };

  rebaseOnto = (src: number, dst: number): void => {
    const s = this.state;
    if (s.rebase) return;
    if (src === LANE.crlf && dst === LANE.main) {
      this.startConflictRebase();
      return;
    }
    const onto = headOf(s.commits, dst);
    if (!onto) return;
    const srcName = s.lanes[src]?.name ?? '';
    const dstName = s.lanes[dst]?.name ?? '';
    this.mut(`rebase ${srcName} onto ${dstName}`, (s2) => ({
      commits: replayLane(s2.commits, src, onto.id, laneCommits(s2.commits, src)),
      lanes: s2.lanes.map((l, i) => (i === src ? { ...l, behind: 0 } : l)),
    }));
    this.toast(`Rebased ${srcName} onto ${dstName}`, { undo: true, icon: 'alt_route' });
  };

  /** The scripted rebase of fix/crlf-diff onto main, which stops on a conflict in its last commit. */
  startConflictRebase = (): void => {
    const s = this.state;
    if (s.rebase) return;
    const onto = headOf(s.commits, LANE.main);
    const lc = laneCommits(s.commits, LANE.crlf);
    const pending = lc[2];
    if (!onto || !pending) return;
    this.runOp('Rebasing fix/crlf-diff onto main', 900, () => {
      this.mut('rebase fix/crlf-diff onto main', (s2) => ({
        commits: replayLane(s2.commits, LANE.crlf, onto.id, lc.slice(0, 2)),
        rebase: { snap: snapshotOf(s2), pending, resolved: false },
        mc: NO_CHOICES,
        bottom: 'merge',
        sel: WIP,
        rp: 'auto',
      }));
      this.toast('Rebase paused on "Handle mixed line endings" — 1 conflicted file', {
        icon: 'warning',
      });
      this.scrollTo(maxCol(this.state.commits) + 1, LANE.crlf);
    });
  };

  continueRebase = (): void => {
    const rb = this.state.rebase;
    if (!rb) return;
    if (!rb.resolved) {
      this.toast('Resolve src/diff/eol.ts before continuing');
      return;
    }
    this.mut('rebase fix/crlf-diff onto main', (s2) => {
      const prev = headOf(s2.commits, LANE.crlf);
      if (!prev) return null;
      return {
        commits: [
          ...s2.commits,
          { ...rb.pending, parents: [prev.id], col: maxCol(s2.commits) + 1 },
        ],
        rebase: null,
        bottom: 'diff',
        lanes: s2.lanes.map((l, i) => (i === LANE.crlf ? { ...l, conflict: null } : l)),
        sel: rb.pending.id,
      };
    });
    this.toast('Rebased fix/crlf-diff onto main — 3 commits replayed', {
      undo: true,
      icon: 'check_circle',
    });
  };

  abortRebase = (): void => {
    const rb = this.state.rebase;
    if (!rb) return;
    this.set({ ...rb.snap, rebase: null, bottom: 'diff' });
    this.toast('Rebase aborted — fix/crlf-diff is back where it was', { icon: 'undo' });
  };

  skipRebase = (): void => {
    this.mut('skip commit', (s2) => ({
      rebase: null,
      bottom: 'diff',
      lanes: s2.lanes.map((l, i) => (i === LANE.crlf ? { ...l, conflict: null, ahead: 2 } : l)),
    }));
    this.toast('Skipped "Handle mixed line endings" — rebase finished with 2 commits', {
      undo: true,
    });
  };

  markResolved = (): void => {
    const s = this.state;
    const all = (s.mc.h1.c || s.mc.h1.i) && (s.mc.h2.c || s.mc.h2.i);
    if (!all || !s.rebase) {
      this.toast('Choose a side for every conflict first');
      return;
    }
    const rb = s.rebase;
    this.set({ rebase: { ...rb, resolved: true }, bottom: 'diff', selFile: null });
    this.toast('Marked src/diff/eol.ts resolved — press Continue', { icon: 'check_circle' });
  };

  // ---------------------------------------------------------------- interactive rebase

  openInteractiveRebase = (li: number, onto: number): void => {
    const s = this.state;
    this.set({
      modal: 'ir',
      irLane: li,
      irOnto: onto,
      irFocus: 0,
      ir: laneCommits(s.commits, li).map((c) => ({
        id: c.id,
        action: 'pick' as const,
        msg: c.msg,
      })),
    });
  };

  runInteractiveRebase = (): void => {
    const s = this.state;
    const plan = planRebase(s.ir);
    const onto = headOf(s.commits, s.irOnto);
    if (!onto) return;
    const laneName = s.lanes[s.irLane]?.name ?? '';
    const ontoName = s.lanes[s.irOnto]?.name ?? '';
    this.set({ modal: null });
    this.mut(`interactive rebase ${laneName}`, (s2) => {
      const items: Commit[] = [];
      for (const r of plan) {
        const c = s2.commits.find((x) => x.id === r.id);
        if (c) items.push({ ...c, msg: r.msg });
      }
      return { commits: replayLane(s2.commits, s2.irLane, onto.id, items) };
    });
    this.toast(`Rebased ${laneName} onto ${ontoName} — ${plan.length} commits`, {
      undo: true,
      icon: 'alt_route',
    });
  };

  // ---------------------------------------------------------------- commit actions

  cherryPick = (id: string): void => {
    const s = this.state;
    const c = s.commits.find((x) => x.id === id);
    const h = headOf(s.commits, s.head);
    if (!c || !h) return;
    this.mut(`cherry-pick ${sha(id)}`, (s2) => ({
      commits: [
        ...s2.commits,
        {
          ...c,
          id: this.newId(),
          lane: s2.head,
          parents: [h.id],
          col: maxCol(s2.commits) + 1,
          tags: [],
          files: filesFor(c),
        },
      ],
    }));
    this.toast(`Cherry-picked "${c.msg}" onto ${s.lanes[s.head]?.name ?? ''}`, {
      undo: true,
      icon: 'check_circle',
    });
  };

  revert = (id: string): void => {
    const s = this.state;
    const c = s.commits.find((x) => x.id === id);
    if (!c) return;
    this.confirm({
      title: 'Revert this commit?',
      body: `Creates a new commit on ${s.lanes[s.head]?.name ?? ''}:\n\nRevert "${c.msg}"\n\nThis reverts commit ${sha(id, 40)}.`,
      label: 'Revert',
      run: () => {
        this.mut(`revert ${sha(id)}`, (s2) => {
          const h = headOf(s2.commits, s2.head);
          if (!h) return null;
          return {
            commits: [
              ...s2.commits,
              {
                id: this.newId(),
                lane: s2.head,
                parents: [h.id],
                msg: `Revert "${c.msg}"`,
                author: 'AR',
                col: maxCol(s2.commits) + 1,
                ts: this.clock.now(),
                tags: [],
                co: [],
                body: '',
                files: filesFor(c),
              },
            ],
          };
        });
        this.toast(`Reverted "${c.msg}"`, { undo: true });
      },
    });
  };

  dropCommit = (id: string): void => {
    const s = this.state;
    const c = s.commits.find((x) => x.id === id);
    if (!c) return;
    this.confirm({
      title: 'Drop this commit?',
      body: `"${c.msg}" will be removed from ${s.lanes[c.lane]?.name ?? ''} and later commits replayed. Undo (Ctrl+Z) restores it.`,
      label: 'Drop commit',
      danger: true,
      run: () => {
        this.mut(`drop ${sha(id)}`, (s2) => ({
          commits: s2.commits
            .filter((x) => x.id !== id)
            .map((x) =>
              x.parents.includes(id)
                ? { ...x, parents: x.parents.map((p) => (p === id ? (c.parents[0] ?? p) : p)) }
                : x,
            ),
        }));
        this.toast(`Dropped "${c.msg}"`, { undo: true });
      },
    });
  };

  openReset = (id: string): void => {
    this.set({ modal: 'reset', resetTarget: id, resetMode: 'mixed' });
  };

  /** Commits that leave the current branch when it is reset to `target`. */
  resetLost(target: Commit | undefined): Commit[] {
    const s = this.state;
    if (!target) return [];
    return s.commits.filter(
      (c) => c.lane === s.head && c.lane === target.lane && c.col > target.col,
    );
  }

  doReset = (): void => {
    const s = this.state;
    const t = s.commits.find((c) => c.id === s.resetTarget);
    if (!t) return;
    const mode: ResetMode = s.resetMode;
    const gone = this.resetLost(t);
    this.set({ modal: null });
    this.mut(`${mode} reset to ${sha(t.id)}`, (s2) => {
      const files: WipFile[] = [];
      for (const c of gone) {
        for (const f of filesFor(c)) {
          if (!files.some((x) => x.p === f.p))
            files.push({ ...f, st: mode === 'soft' ? 's' : 'u' });
        }
      }
      const ids = new Set(gone.map((c) => c.id));
      return {
        commits: s2.commits.filter((c) => !ids.has(c.id)),
        wip:
          mode === 'hard'
            ? []
            : [...s2.wip, ...files.filter((f) => !s2.wip.some((w) => w.p === f.p))],
      };
    });
    const label = mode.charAt(0).toUpperCase() + mode.slice(1);
    this.toast(`${label} reset ${s.lanes[s.head]?.name ?? ''} to ${sha(t.id)}`, {
      undo: true,
      icon: 'restart_alt',
    });
  };

  copySha = (id: string): void => {
    try {
      void navigator.clipboard.writeText(sha(id, 40)).catch(() => undefined);
    } catch {
      // Clipboard access can be denied; the toast still confirms the SHA.
    }
    this.toast(`Copied ${sha(id)}`, { icon: 'content_copy' });
  };

  // ---------------------------------------------------------------- pull requests

  createPullRequest = (): void => {
    const s = this.state;
    const f = s.prForm;
    this.set({ modal: null });
    this.mut('open PR', (s2) => ({
      lanes: s2.lanes.map((l, i) => (i === f.src ? { ...l, pr: 45 } : l)),
    }));
    this.toast(
      `${f.draft ? 'Opened draft PR #45: ' : 'Opened PR #45: '}${f.title || (s.lanes[f.src]?.name ?? '')}`,
      {
        icon: 'call_merge',
        undo: true,
      },
    );
  };

  openPullRequestForm = (src: number, dst: number = this.state.prForm.dst): void => {
    this.set({ modal: 'pr', prForm: { src, dst, title: '', draft: true } });
  };

  mergePullRequest = (): void => {
    this.confirm({
      title: 'Merge PR #42 with a failing check?',
      body: '"test · unit" is failing (3 tests in auth/keychain.spec.ts). Lena Fischer requested changes. You can still squash-merge into develop.',
      label: 'Squash and merge',
      danger: true,
      run: () => {
        this.merge(LANE.oauth, LANE.develop);
      },
    });
  };

  // ---------------------------------------------------------------- clone

  startClone = (): void => {
    const c = this.state.clone;
    if (!/^(https?:\/\/|git@)/.test(c.url)) {
      this.toast("That doesn't look like a Git URL", {
        kind: 'error',
        icon: 'error',
        fix: 'Use https://… or git@host:owner/repo.git',
      });
      return;
    }
    const t0 = this.clock.now();
    this.clock.clearInterval(this.cloneTimer);
    this.cloneTimer = this.clock.setInterval(() => {
      const p = Math.min(100, Math.round(((this.clock.now() - t0) / 2200) * 100));
      this.set((s) => ({ clone: { ...s.clone, pct: p } }));
      if (p >= 100) {
        this.clock.clearInterval(this.cloneTimer);
        this.set((s) => ({ modal: null, clone: { ...s.clone, pct: null } }));
        this.toast(`Cloned into ${c.dest}`, {
          icon: 'check_circle',
          actions: [
            {
              label: 'Open',
              run: () => {
                this.set({ active: 0 });
              },
            },
          ],
        });
      }
    }, 80);
  };

  // ---------------------------------------------------------------- layout and misc

  confirm = (c: Confirm): void => {
    this.set({ confirm: c });
  };

  runConfirm = (): void => {
    const c = this.state.confirm;
    if (!c) return;
    this.set({ confirm: null });
    c.run();
  };

  openModal = (modal: Modal): void => {
    this.set({ modal });
  };

  closeModal = (): void => {
    this.set({ modal: null, confirm: null });
  };

  closeMenus = (): void => {
    const s = this.state;
    if (s.ctx || s.pullMenu || s.drop) this.set({ ctx: null, pullMenu: false, drop: null });
  };

  closeAllOverlays = (): boolean => {
    const s = this.state;
    if (s.palette || s.modal || s.confirm || s.ctx || s.drop || s.pullMenu) {
      this.set({
        palette: false,
        modal: null,
        confirm: null,
        ctx: null,
        drop: null,
        pullMenu: false,
      });
      return true;
    }
    return false;
  };

  newTab = (): void => {
    this.set((s) => ({
      tabs: [...s.tabs, { name: 'New tab', kind: 'start' }],
      active: s.tabs.length,
    }));
  };

  closeTab = (i: number): void => {
    this.set((s) => {
      if (s.tabs.length === 1) return null;
      return {
        tabs: s.tabs.filter((_t, k) => k !== i),
        active: Math.max(0, Math.min(s.active, s.tabs.length - 2)),
      };
    });
  };

  openTerminal = (): void => {
    this.toast('Opened ~/code/git-averse-demo in your terminal', { icon: 'terminal' });
  };

  openShortcuts = (): void => {
    this.set({ modal: 'keys' });
  };

  cycleTheme = (): void => {
    this.set((s) => ({
      theme: s.theme === 'dark' ? 'light' : s.theme === 'light' ? 'hc' : 'dark',
    }));
  };

  loadMore = (): void => {
    this.set((s) => ({ loaded: Math.min(TOTAL_COMMITS, s.loaded + 2000) }));
    this.toast('Loaded 2,000 older commits');
  };

  toggleHidden = (li: number): void => {
    this.set((s) => ({ hidden: { ...s.hidden, [li]: !s.hidden[li] }, smart: false }));
  };

  toggleSolo = (li: number): void => {
    this.set((s) => ({ solo: s.solo === li ? null : li, smart: false }));
  };

  setPullMode = (mode: AppState['pullMode'], label: string): void => {
    this.set({ pullMode: mode, pullMenu: false });
    this.toast(`Default pull: ${label}`);
  };

  // ---------------------------------------------------------------- command palette

  paletteItems(): PaletteItem[] {
    const s = this.state;
    const item = (section: string, label: string, keys: string, run: () => void): PaletteItem => ({
      section,
      label,
      keys,
      run,
    });
    return [
      item('Commands', 'Fetch all remotes', 'Ctrl Shift F', this.fetch),
      item('Commands', 'Pull', 'Ctrl Shift L', this.pull),
      item('Commands', 'Push', 'Ctrl Shift P', this.push),
      item('Commands', 'Stage all and commit', 'Ctrl Shift Enter', () => {
        this.stageAll();
        this.set({ sel: WIP });
      }),
      item('Commands', 'Stash all changes', '', this.stash),
      item('Commands', 'Pop latest stash', '', this.popTop),
      item('Commands', 'Rebase fix/crlf-diff onto main', '', this.startConflictRebase),
      item('Commands', 'Interactive rebase feature/graph-minimap onto develop', '', () => {
        this.openInteractiveRebase(LANE.minimap, LANE.develop);
      }),
      item('Commands', 'Create pull request…', '', () => {
        this.openModal('pr');
      }),
      item('Commands', 'Clone repository…', 'Ctrl Shift O', () => {
        this.openModal('clone');
      }),
      item('Commands', 'Undo', 'Ctrl Z', this.undo),
      item('Commands', 'Redo', 'Ctrl Shift Z', this.redo),
      item('Commands', 'Keyboard shortcuts', 'Ctrl /', this.openShortcuts),
      item('Commands', 'Toggle left panel', 'Ctrl J', () => {
        this.set((x) => ({ leftOpen: !x.leftOpen }));
      }),
      item('Commands', 'Toggle right panel', 'Ctrl K', () => {
        this.set((x) => ({ rightOpen: !x.rightOpen }));
      }),
      item('Commands', 'Open in terminal', 'Ctrl `', this.openTerminal),
      item('Commands', 'New tab', 'Ctrl T', this.newTab),
      item('Settings', 'Theme: Dark', '', () => {
        this.set({ theme: 'dark' });
      }),
      item('Settings', 'Theme: Light', '', () => {
        this.set({ theme: 'light' });
      }),
      item('Settings', 'Theme: High contrast', '', () => {
        this.set({ theme: 'hc' });
      }),
      ...s.lanes.map((l, i) =>
        item('Branches', `Checkout ${l.name}`, '', () => {
          this.checkout(i);
        }),
      ),
      ...s.wip.map((f) =>
        item('Files', f.p, '', () => {
          this.set({ sel: WIP, selFile: { p: f.p, s: f.s, src: 'wip' }, bottom: 'diff' });
        }),
      ),
      item('Repositories', 'git-averse-demo', 'Ctrl 1', () => {
        this.set({ active: 0 });
      }),
      item('Repositories', 'linux', 'Ctrl 2', () => {
        this.set({ active: 1 });
      }),
      item('Worktrees', '../git-averse-demo-oauth · feature/oauth-login', '', () => {
        this.toast('Opened worktree in a new tab');
      }),
      item('Profiles', 'Switch profile: Work', '', () => {
        this.toast('Switched to profile Work');
      }),
    ];
  }

  openPalette = (): void => {
    this.set({ palette: true, pq: '', pIdx: 0 });
  };

  runPaletteItem = (it: PaletteItem): void => {
    this.set({ palette: false, pq: '', pIdx: 0 });
    it.run();
  };

  // ---------------------------------------------------------------- keyboard navigation

  /** Moves the selection through time (H/L) along the current lane. */
  stepTime = (right: boolean): void => {
    const s = this.state;
    const cur = this.cursor();
    if (!cur) return;
    const list = laneCommits(s.commits, cur.lane);
    const nx = right
      ? list.find((c) => c.col > cur.col)
      : [...list].reverse().find((c) => c.col < cur.col);
    if (nx) this.select(nx.id);
    else if (right && cur.lane === this.headLane() && s.sel !== WIP) this.selectWip();
  };

  /** Moves the selection to the nearest commit on the lane below/above (J/K). */
  stepLane = (down: boolean): void => {
    const s = this.state;
    const cur = this.cursor();
    if (!cur) return;
    const vis = visibleLanes(s.lanes.length, {
      hidden: s.hidden,
      solo: s.solo,
      smart: false,
      head: s.head,
    });
    const li = vis[vis.indexOf(cur.lane) + (down ? 1 : -1)];
    if (li === undefined) return;
    const list = laneCommits(s.commits, li);
    const first = list[0];
    if (!first) return;
    const best = list.reduce(
      (a, b) => (Math.abs(b.col - cur.col) < Math.abs(a.col - cur.col) ? b : a),
      first,
    );
    this.select(best.id);
  };

  private cursor(): { lane: number; col: number } | undefined {
    const s = this.state;
    if (s.sel === WIP) return { lane: this.headLane(), col: maxCol(s.commits) + 1 };
    return s.commits.find((c) => c.id === s.sel);
  }

  dispose(): void {
    this.clock.clearInterval(this.opTimer);
    this.clock.clearInterval(this.cloneTimer);
    this.listeners.clear();
  }
}
