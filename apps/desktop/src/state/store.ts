// Application store. Holds the view model and UI state of every tab and implements every user
// action. A tab is either the in-memory demo repository (each change records a snapshot for
// Undo/Redo) or a real repository, whose actions go through the Electron bridge to the
// headless core and come back as a fresh snapshot (Undo/Redo use the core's journal).
import {
  diffFor,
  filesFor,
  LANE,
  LANES,
  makeCommits,
  registerAuthors,
  sha,
  STASH0,
  WIP0,
} from '../data/demo';
import { headOf, laneCommits, maxCol, visibleLanes } from '../model/graph';
import { NO_CHOICES } from '../model/merge';
import { planRebase, replayLane } from '../model/rebase';

import { detectBridge } from './bridge';
import { type Clock, browserClock } from './clock';
import {
  type AppState,
  type Confirm,
  type HistoryEntry,
  type Modal,
  type ResetMode,
  type Snapshot,
  type Tab,
  type ToastOptions,
  WIP,
} from './types';

import type {
  CredentialAnswer,
  DiffTarget,
  GitBridge,
  OpOutcome,
  RepoOp,
  RepoSnapshot,
} from '../../shared/bridge';
import type { Churn, Commit, FileChange, WipFile } from '../model/types';

type Patch = Partial<AppState>;
type Updater = Patch | ((s: AppState) => Patch | null);

const HISTORY_LIMIT = 60;
const TOAST_MS = 5200;
const MAX_TOASTS = 4;
export const TOTAL_COMMITS = 48213;
/** Commits added by "Load older" in a real repository. */
const LOAD_STEP = 1000;
/** Commits whose size (churn) is loaded in the background, newest first. */
const CHURN_BUDGET = 400;
const CHURN_CHUNK = 40;
/** Coalesces bursts of watcher events into one refresh. */
const REFRESH_DEBOUNCE_MS = 250;

const fileName = (p: string): string => p.split('/').pop() ?? p;

/** State that belongs to one tab (saved and restored when switching tabs). */
const SLICE_KEYS = [
  'commits',
  'lanes',
  'head',
  'sel',
  'wip',
  'stashes',
  'refs',
  'rebase',
  'hunkStaged',
  'mc',
  'bottom',
  'selFile',
  'selLines',
  'hist',
  'fut',
  'summary',
  'desc',
  'amend',
  'hidden',
  'solo',
  'smart',
  'search',
  'loaded',
  'repo',
  'diff',
  'rp',
  'showBase',
  'hook',
  'hookFailedOnce',
  'lastFetch',
] as const satisfies readonly (keyof AppState)[];
type SliceKey = (typeof SLICE_KEYS)[number];
type Slice = Pick<AppState, SliceKey>;

function pickSlice(s: AppState): Slice {
  const out: Partial<Record<SliceKey, unknown>> = {};
  for (const k of SLICE_KEYS) out[k] = s[k];
  // Every SliceKey was copied from an AppState just above.
  return out as Slice;
}

/** The demo repository's tab state (the prototype's starting point). */
function demoSlice(): Slice {
  return {
    commits: makeCommits(),
    lanes: LANES.map((l) => ({ ...l })),
    head: LANE.develop,
    sel: WIP,
    wip: WIP0.map((f) => ({ ...f })),
    stashes: STASH0.map((s) => ({ ...s })),
    refs: [],
    rebase: null,
    hunkStaged: { 'src/palette/rank.ts': { 1: true } },
    mc: NO_CHOICES,
    bottom: 'diff',
    selFile: { p: 'src/palette/rank.ts', s: 'M', src: 'wip' },
    selLines: {},
    hist: [],
    fut: [],
    summary: '',
    desc: '',
    amend: false,
    hidden: {},
    solo: null,
    smart: false,
    search: '',
    loaded: 2000,
    repo: null,
    diff: null,
    rp: 'auto',
    showBase: false,
    hook: null,
    hookFailedOnce: false,
    lastFetch: '4 min ago',
  };
}

/** An empty tab (behind the start screen). */
function emptySlice(): Slice {
  return {
    ...demoSlice(),
    commits: [],
    lanes: [],
    head: 0,
    wip: [],
    stashes: [],
    hunkStaged: {},
    selFile: null,
    loaded: 0,
    lastFetch: 'never',
  };
}

const DEMO_TAB: Tab = { id: 'demo', name: 'git-averse-demo', kind: 'repo' };

export function initialState(withBridge = false): AppState {
  return {
    ...(withBridge ? emptySlice() : demoSlice()),
    tabs: withBridge
      ? [{ id: 'start', name: 'New tab', kind: 'start' }]
      : [DEMO_TAB, { id: 'linux', name: 'linux', kind: 'loading' }],
    active: 0,
    theme: 'dark',
    hoverLane: null,
    hoverNode: null,
    diffMode: 'unified',
    ws: false,
    skipHooks: false,
    modal: null,
    confirm: null,
    palette: false,
    pq: '',
    pIdx: 0,
    ctx: null,
    toasts: [],
    op: null,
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
    startQ: '',
    zoom: 1,
    sizeBy: 'lines',
    credential: null,
    recents: null,
    pushRemote: 'origin',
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

/** Keeps what was already loaded for a commit (files, body, size) across refreshes. */
function mergeCommits(prev: readonly Commit[], next: readonly Commit[]): Commit[] {
  const known = new Map(prev.map((c) => [c.id, c]));
  return next.map((c) => {
    const k = known.get(c.id);
    if (!k) return c;
    return {
      ...c,
      ...(k.files ? { files: k.files } : {}),
      ...(k.churn ? { churn: k.churn } : {}),
      ...(k.signed !== undefined ? { signed: k.signed } : {}),
      body: k.body || c.body,
      co: k.co.length ? k.co : c.co,
    };
  });
}

/** The tab state for a snapshot, keeping the selection and loaded details where possible. */
function sliceFromSnapshot(snap: RepoSnapshot, prev: Slice): Partial<Slice> {
  const commits = mergeCommits(prev.commits, snap.commits);
  const sel = prev.sel !== WIP && commits.some((c) => c.id === prev.sel) ? prev.sel : WIP;
  let selFile = prev.selFile;
  if (selFile?.src === 'wip') {
    const f = snap.wip.find((w) => w.p === selFile?.p);
    if (!f) {
      const first = snap.wip[0];
      selFile = sel === WIP && first ? { p: first.p, s: first.s, src: 'wip' } : null;
    } else if (selFile.area === 'staged' && f.st === 'u')
      selFile = { ...selFile, area: 'unstaged' };
    else if (selFile.area !== 'staged' && f.st === 's') selFile = { ...selFile, area: 'staged' };
  }
  if (selFile?.src === 'commit' && sel === WIP) selFile = null;
  if (!selFile && sel === WIP && snap.wip[0]) {
    const first = snap.wip[0];
    selFile = {
      p: first.p,
      s: first.s,
      src: 'wip',
      ...(first.st === 's' ? { area: 'staged' as const } : {}),
    };
  }
  const done = snap.journal.filter((j) => !j.undone);
  const undone = snap.journal.filter((j) => j.undone).reverse();
  return {
    commits,
    lanes: snap.lanes,
    head: snap.head,
    wip: snap.wip,
    stashes: snap.stashes,
    refs: snap.refs,
    sel,
    selFile,
    loaded: snap.loaded,
    hist: done.map((j) => ({ label: j.label })),
    fut: undone.map((j) => ({ label: j.label })),
    rebase: null,
    bottom: 'diff',
    hidden: Object.fromEntries(
      Object.entries(prev.hidden).filter(([k]) => Number(k) < snap.lanes.length),
    ),
    solo: prev.solo !== null && prev.solo < snap.lanes.length ? prev.solo : null,
    repo: {
      path: snap.path,
      name: snap.name,
      headName: snap.headName,
      headState: snap.headState,
      branches: snap.branches,
      tags: snap.tags,
      remotes: snap.remotes,
      operation: snap.operation,
      conflicted: snap.conflicted,
      journal: snap.journal,
      complete: snap.complete,
    },
  };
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

interface RunOptions {
  /** Status-bar text while it runs. */
  readonly progress: string;
  /** Toast on success (none when omitted). */
  readonly done?: string;
  readonly icon?: string;
  /** The success toast offers Undo. */
  readonly undoable?: boolean;
  readonly onFail?: (message: string) => void;
}

export class AppStore {
  private state: AppState;
  private readonly listeners = new Set<() => void>();
  private seq = 0;
  private opTimer: unknown = null;
  private cloneTimer: unknown = null;
  private view: ViewHooks = {};
  /** Saved state of the tabs that are not active, by tab id. */
  private readonly slices = new Map<string, Slice>();
  /** Real repositories changed on disk while their tab was in the background. */
  private readonly stale = new Set<string>();
  private readonly churnAsked = new Map<string, Set<string>>();
  private refreshTimer: unknown = null;
  private readonly unsubscribe: (() => void)[] = [];
  private readonly bridge: GitBridge | null;

  constructor(
    private readonly clock: Clock = browserClock,
    initial: Partial<AppState> = {},
    bridge: GitBridge | null = detectBridge(),
  ) {
    this.bridge = bridge;
    this.state = { ...initialState(bridge !== null), ...initial };
    if (bridge) {
      this.unsubscribe.push(
        bridge.onChanged((repoId) => {
          this.repoChanged(repoId);
        }),
        bridge.onCredential((prompt) => {
          this.set({ credential: prompt, modal: 'credential' });
        }),
        bridge.onProgress((repoId, label, pct) => {
          if (this.activeTab()?.repoId === repoId && this.state.op) {
            this.set({ op: { label: label || this.state.op.label, pct } });
          }
        }),
      );
    }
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

  /** True inside the Electron app (real repositories can be opened). */
  get hasBridge(): boolean {
    return this.bridge !== null;
  }

  private newId(): string {
    this.seq += 1;
    return `n${this.clock.now().toString(36)}${this.seq.toString(36)}`;
  }

  /** Applies a demo repository change and records it for Undo. */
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

  private error(message: string, o: Omit<ToastOptions, 'kind'> = {}): void {
    this.toast(message, { kind: 'error', icon: 'error', ...o });
  }

  /** Simulated long-running operation with progress in the status bar (demo). */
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
    if (this.real()) return;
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

  // ---------------------------------------------------------------- tabs and real repositories

  activeTab(): Tab | undefined {
    return this.state.tabs[this.state.active];
  }

  /** The active tab's real repository, or null for the demo, start and loading tabs. */
  real(): { repoId: string; path: string } | null {
    const t = this.activeTab();
    return t?.repoId !== undefined && t.path !== undefined && this.bridge
      ? { repoId: t.repoId, path: t.path }
      : null;
  }

  private notConnected(what: string): void {
    this.toast(`${what} isn't connected to real repositories yet.`, { icon: 'construction' });
  }

  /** Switches tabs, saving the current tab's state and restoring the target's. */
  activateTab = (i: number): void => {
    const s = this.state;
    const next = s.tabs[i];
    if (!next || i === s.active) return;
    const cur = s.tabs[s.active];
    if (cur) this.slices.set(cur.id, pickSlice(s));
    const restored = this.slices.get(next.id);
    this.slices.delete(next.id);
    this.set({
      active: i,
      ...(restored ?? {}),
      ctx: null,
      drop: null,
      hoverNode: null,
      hoverLane: null,
    });
    if (next.repoId !== undefined && this.stale.delete(next.repoId)) void this.refresh();
  };

  /** Adds a tab (or replaces the active start tab) and shows it with `slice`. */
  private showTab(tab: Tab, slice: Slice): void {
    const s = this.state;
    const cur = s.tabs[s.active];
    const replace = cur?.kind === 'start';
    if (cur && !replace) this.slices.set(cur.id, pickSlice(s));
    const tabs = replace ? s.tabs.map((t, k) => (k === s.active ? tab : t)) : [...s.tabs, tab];
    this.set({
      tabs,
      active: replace ? s.active : tabs.length - 1,
      ...slice,
      ctx: null,
      drop: null,
      hoverNode: null,
      hoverLane: null,
    });
  }

  openDemo = (): void => {
    const i = this.state.tabs.findIndex((t) => t.id === DEMO_TAB.id);
    if (i >= 0) {
      this.activateTab(i);
      return;
    }
    this.showTab(DEMO_TAB, demoSlice());
  };

  /** Opens a repository folder in a tab (or switches to it if it is already open). */
  openRepository = async (path: string): Promise<boolean> => {
    const bridge = this.bridge;
    if (!bridge) {
      this.toast('Opening folders needs the desktop app.', { icon: 'desktop_windows' });
      return false;
    }
    const existing = this.state.tabs.findIndex((t) => t.path === path);
    if (existing >= 0) {
      this.activateTab(existing);
      return true;
    }
    this.set({ op: { label: `Opening ${path}`, pct: -1 } });
    const r = await bridge.open(path);
    this.set({ op: null });
    if (!r.ok) {
      this.error(`Could not open ${path}`, { fix: r.error.message });
      return false;
    }
    const snap = r.value;
    const again = this.state.tabs.findIndex((t) => t.repoId === snap.repoId);
    if (again >= 0) {
      this.activateTab(again);
      return true;
    }
    registerAuthors(snap.authors);
    this.showTab(
      {
        id: `repo:${snap.repoId}`,
        name: snap.name,
        kind: 'repo',
        path: snap.path,
        repoId: snap.repoId,
      },
      { ...emptySlice(), ...sliceFromSnapshot(snap, emptySlice()), lastFetch: 'not yet' },
    );
    this.set({ pushRemote: snap.remotes[0]?.remote ?? 'origin' });
    void this.loadRecents();
    void this.loadDiff();
    void this.loadChurn(snap.repoId);
    this.scrollTo(maxCol(this.state.commits) + 1, this.state.head);
    return true;
  };

  /** Asks for a folder and opens it. */
  pickRepository = async (): Promise<void> => {
    if (!this.bridge) {
      this.toast('Opening folders needs the desktop app — this is the demo repository.', {
        icon: 'desktop_windows',
      });
      return;
    }
    const path = await this.bridge.pickFolder();
    if (path) await this.openRepository(path);
  };

  /** Opens folders dropped on the window. */
  openDropped = async (files: readonly File[]): Promise<void> => {
    const bridge = this.bridge;
    if (!bridge) return;
    for (const f of files) {
      const path = bridge.pathForFile(f);
      if (path) await this.openRepository(path);
    }
  };

  loadRecents = async (): Promise<void> => {
    if (!this.bridge) return;
    const r = await this.bridge.recents();
    if (r.ok) this.set({ recents: r.value });
  };

  /** Startup inside Electron: recents, then repositories named on the command line. */
  start = async (): Promise<void> => {
    if (!this.bridge) return;
    await this.loadRecents();
    for (const p of await this.bridge.launchPaths()) await this.openRepository(p);
  };

  private applySnapshot(repoId: string, snap: RepoSnapshot): void {
    registerAuthors(snap.authors);
    const i = this.state.tabs.findIndex((t) => t.repoId === repoId);
    const tab = this.state.tabs[i];
    if (!tab) return;
    if (i === this.state.active) {
      this.set(sliceFromSnapshot(snap, pickSlice(this.state)));
      void this.loadDiff();
    } else {
      const saved = this.slices.get(tab.id);
      if (saved) this.slices.set(tab.id, { ...saved, ...sliceFromSnapshot(snap, saved) });
    }
    void this.loadChurn(repoId);
  }

  /** Reloads the active real repository (after changes on disk, or "Load older"). */
  refresh = async (limit?: number): Promise<void> => {
    const r = this.real();
    if (!r || !this.bridge) return;
    const res = await this.bridge.refresh(r.repoId, limit);
    if (res.ok) this.applySnapshot(r.repoId, res.value);
    else this.error('Could not refresh the repository', { fix: res.error.message });
  };

  private repoChanged(repoId: string): void {
    if (this.activeTab()?.repoId !== repoId) {
      this.stale.add(repoId);
      return;
    }
    // Watchers report bursts (an editor save touches several files): refresh once.
    if (this.refreshTimer !== null) return;
    this.refreshTimer = this.clock.setTimeout(() => {
      this.refreshTimer = null;
      if (!this.state.op) void this.refresh();
    }, REFRESH_DEBOUNCE_MS);
  }

  /** Loads commit sizes (lines changed) in the background, newest first. */
  private async loadChurn(repoId: string): Promise<void> {
    const bridge = this.bridge;
    if (!bridge) return;
    const asked = this.churnAsked.get(repoId) ?? new Set<string>();
    this.churnAsked.set(repoId, asked);
    const commitsOf = (): readonly Commit[] => {
      const i = this.state.tabs.findIndex((t) => t.repoId === repoId);
      const tab = this.state.tabs[i];
      if (!tab) return [];
      return i === this.state.active
        ? this.state.commits
        : (this.slices.get(tab.id)?.commits ?? []);
    };
    const todo = [...commitsOf()]
      .reverse()
      .filter((c) => !c.churn && !asked.has(c.id))
      .slice(0, Math.max(0, CHURN_BUDGET - asked.size));
    for (let k = 0; k < todo.length; k += CHURN_CHUNK) {
      const chunk = todo.slice(k, k + CHURN_CHUNK).map((c) => c.id);
      for (const id of chunk) asked.add(id);
      const r = await bridge.churn(repoId, chunk);
      if (!r.ok) return;
      this.mergeIntoCommits(repoId, (c) => {
        const ch: Churn | undefined = r.value[c.id];
        return ch ? { ...c, churn: ch } : c;
      });
    }
  }

  /** Updates commits of a real repository's tab, active or not. */
  private mergeIntoCommits(repoId: string, fn: (c: Commit) => Commit): void {
    const i = this.state.tabs.findIndex((t) => t.repoId === repoId);
    const tab = this.state.tabs[i];
    if (!tab) return;
    if (i === this.state.active) this.set((s) => ({ commits: s.commits.map(fn) }));
    else {
      const saved = this.slices.get(tab.id);
      if (saved) this.slices.set(tab.id, { ...saved, commits: saved.commits.map(fn) });
    }
  }

  /** Loads the diff of the selected file of a real repository. */
  loadDiff = async (): Promise<void> => {
    const r = this.real();
    const bridge = this.bridge;
    const s = this.state;
    const f = s.selFile;
    if (!r || !bridge) return;
    if (!f) {
      this.set({ diff: null });
      return;
    }
    const target: DiffTarget =
      f.src === 'commit'
        ? { kind: 'commit', oid: s.sel }
        : f.area === 'staged'
          ? { kind: 'staged' }
          : { kind: 'unstaged' };
    const key = JSON.stringify([r.repoId, target, f.p, s.wip.find((w) => w.p === f.p)?.st ?? '']);
    this.set({ diff: { key, loading: true } });
    const res = await bridge.diff(r.repoId, target, f.p);
    if (this.state.diff?.key !== key) return;
    this.set({
      diff: res.ok
        ? { key, loading: false, data: res.value }
        : { key, loading: false, error: res.error.message },
    });
  };

  /** Loads files, message body and signature of a real commit when it is selected. */
  private async loadDetails(id: string): Promise<void> {
    const r = this.real();
    const bridge = this.bridge;
    if (!r || !bridge) return;
    const res = await bridge.details(r.repoId, id);
    if (!res.ok) {
      this.error('Could not load the commit', { fix: res.error.message });
      return;
    }
    const d = res.value;
    registerAuthors(d.authors);
    this.mergeIntoCommits(r.repoId, (c) =>
      c.id === id
        ? { ...c, files: d.files, body: d.body, co: d.coAuthors, churn: d.churn, signed: d.signed }
        : c,
    );
    const s = this.state;
    if (s.sel === id && s.selFile?.src !== 'commit') {
      const f = d.files[0];
      this.set({ selFile: f ? { p: f.p, s: f.s, src: 'commit' } : null });
      void this.loadDiff();
    }
  }

  /** Runs a repository operation through the core and shows the result. */
  private async run(op: RepoOp, o: RunOptions): Promise<OpOutcome | null> {
    const r = this.real();
    const bridge = this.bridge;
    if (!r || !bridge) return null;
    this.set({ op: { label: o.progress, pct: -1 } });
    const res = await bridge.run(r.repoId, op);
    this.set({ op: null });
    if (!res.ok) {
      if (o.onFail) o.onFail(res.error.message);
      else this.error(res.error.message);
      return null;
    }
    this.applySnapshot(r.repoId, res.value.snapshot);
    if (res.value.conflicts) {
      // A merge, rebase, cherry-pick or revert waits for Continue; a re-applied stash does not.
      const sequenced = res.value.snapshot.operation.kind !== 'none';
      this.toast(
        sequenced
          ? 'Stopped on conflicts. Resolve the files marked C, stage them, then press Continue.'
          : 'Your changes conflict here. Resolve the files marked C, then stage them.',
        { icon: 'warning', ms: 9000 },
      );
    } else if (o.done) {
      this.toast(o.done, { icon: o.icon ?? 'check_circle', ...(o.undoable ? { undo: true } : {}) });
    }
    const w = res.value.warnings[0];
    if (w) this.toast(w, { icon: 'info' });
    return res.value;
  }

  respondCredential = async (answer: CredentialAnswer): Promise<void> => {
    const prompt = this.state.credential;
    this.set({ credential: null, modal: null });
    if (prompt && this.bridge) await this.bridge.respondCredential(prompt.requestId, answer);
  };

  // ---------------------------------------------------------------- undo / redo

  undo = (): void => {
    const s = this.state;
    const e = s.hist[s.hist.length - 1];
    if (!e) {
      this.toast('Nothing to undo');
      return;
    }
    if (this.real()) {
      void this.run(
        { type: 'undo' },
        { progress: 'Undoing', done: `Undone: ${e.label}`, icon: 'undo' },
      );
      return;
    }
    if (!e.snap) return;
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
    if (this.real()) {
      void this.run(
        { type: 'redo' },
        { progress: 'Redoing', done: `Redone: ${e.label}`, icon: 'redo' },
      );
      return;
    }
    if (!e.snap) return;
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
    if (this.real()) {
      if (c.files) void this.loadDiff();
      else {
        this.set({ diff: null });
        void this.loadDetails(id);
      }
    }
  };

  selectWip = (): void => {
    const s = this.state;
    const f = s.rebase ? undefined : s.wip[0];
    this.set({
      sel: WIP,
      rp: 'auto',
      selFile: f
        ? { p: f.p, s: f.s, src: 'wip', ...(f.st === 's' ? { area: 'staged' as const } : {}) }
        : null,
      bottom: s.rebase ? 'merge' : 'diff',
      selLines: {},
    });
    this.scrollTo(maxCol(s.commits) + 1, this.headLane());
    void this.loadDiff();
  };

  selectFile = (f: FileChange, src: 'wip' | 'commit', area?: 'unstaged' | 'staged'): void => {
    this.set({
      selFile: { p: f.p, s: f.s, src, ...(area ? { area } : {}) },
      bottom: 'diff',
      selLines: {},
    });
    void this.loadDiff();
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
    if (this.real()) {
      void this.run(
        { type: st === 's' ? 'stage' : 'unstage', paths: [p] },
        {
          progress: `${st === 's' ? 'Staging' : 'Unstaging'} ${fileName(p)}`,
        },
      );
      return;
    }
    this.mut(`${st === 's' ? 'stage' : 'unstage'} ${fileName(p)}`, (s) => ({
      wip: s.wip.map((f) => (f.p === p ? { ...f, st } : f)),
      hunkStaged: { ...s.hunkStaged, [p]: st === 's' ? { 0: true, 1: true } : {} },
    }));
  };

  stageAll = (): void => {
    if (this.real()) {
      void this.run({ type: 'stage', paths: 'all' }, { progress: 'Staging all changes' });
      return;
    }
    this.mut('stage all', (s) => ({ wip: s.wip.map((f) => ({ ...f, st: 's' as const })) }));
  };

  unstageAll = (): void => {
    if (this.real()) {
      void this.run({ type: 'unstage', paths: 'all' }, { progress: 'Unstaging all changes' });
      return;
    }
    this.mut('unstage all', (s) => ({
      wip: s.wip.map((f) => ({ ...f, st: 'u' as const })),
      hunkStaged: {},
    }));
  };

  discard = (p: string): void => {
    const name = fileName(p);
    const real = this.real() !== null;
    this.set({
      confirm: {
        title: `Discard changes to ${name}?`,
        body: real
          ? `The working-copy changes in ${p} will be thrown away (a new file is deleted). Undo (Ctrl+Z) brings them back.`
          : `The working-copy changes in ${p} will be thrown away. You can bring them back with Undo (Ctrl+Z) until you close this repository.`,
        label: 'Discard changes',
        danger: true,
        run: () => {
          if (real) {
            void this.run(
              { type: 'discard', paths: [p] },
              {
                progress: `Discarding ${name}`,
                done: `Discarded changes to ${name}`,
                undoable: true,
              },
            );
            return;
          }
          this.mut(`discard ${name}`, (s) => ({
            wip: s.wip.filter((f) => f.p !== p),
            selFile: null,
          }));
          this.toast(`Discarded changes to ${name}`, { undo: true });
        },
      },
    });
  };

  /** Discards one hunk of the selected working file. */
  discardHunk = (hi: number): void => {
    const f = this.state.selFile;
    if (!f) return;
    if (!this.real()) {
      this.discard(f.p);
      return;
    }
    this.confirm({
      title: 'Discard this hunk?',
      body: `The change is removed from ${f.p}. Undo (Ctrl+Z) brings it back.`,
      label: 'Discard hunk',
      danger: true,
      run: () => {
        void this.run(
          { type: 'discardHunks', path: f.p, hunks: [{ hunk: hi }] },
          {
            progress: 'Discarding hunk',
            done: 'Discarded the hunk',
            undoable: true,
          },
        );
      },
    });
  };

  stageHunk = (hi: number): void => {
    const s = this.state;
    const f = s.selFile;
    if (!f) return;
    if (this.real()) {
      const staged = f.area === 'staged';
      void this.run(
        { type: staged ? 'unstageHunks' : 'stageHunks', path: f.p, hunks: [{ hunk: hi }] },
        {
          progress: staged ? 'Unstaging hunk' : 'Staging hunk',
        },
      );
      return;
    }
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
    if (this.real()) {
      const byHunk = new Map<number, number[]>();
      for (const key of Object.keys(s.selLines)) {
        const [h, l] = key.split(':').map(Number);
        if (h === undefined || l === undefined || Number.isNaN(h) || Number.isNaN(l)) continue;
        byHunk.set(h, [...(byHunk.get(h) ?? []), l]);
      }
      const hunks = [...byHunk].map(([hunk, lines]) => ({
        hunk,
        lines: lines.sort((a, b) => a - b),
      }));
      const staged = f.area === 'staged';
      this.set({ selLines: {} });
      void this.run(
        { type: staged ? 'unstageHunks' : 'stageHunks', path: f.p, hunks },
        {
          progress: `${staged ? 'Unstaging' : 'Staging'} ${n} lines`,
          done: `${staged ? 'Unstaged' : 'Staged'} ${n} lines of ${fileName(f.p)}`,
          undoable: true,
        },
      );
      return;
    }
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
    if (this.real()) {
      void this.realCommit(andPush);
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

  private async realCommit(andPush: boolean): Promise<void> {
    const s = this.state;
    const summary = s.summary.trim();
    const body = s.desc.trim();
    const out = await this.run(
      {
        type: 'commit',
        message: body ? `${summary}\n\n${body}` : summary,
        amend: s.amend,
        noVerify: s.skipHooks,
      },
      {
        progress: s.skipHooks ? 'Committing' : 'Committing · running hooks',
        done: `${s.amend ? 'Amended' : 'Committed'} "${summary}"`,
        undoable: true,
      },
    );
    if (!out) return;
    this.set({ summary: '', desc: '', amend: false });
    if (andPush) this.push();
  }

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
    if (this.real()) {
      void this.run(
        { type: 'fetch' },
        { progress: 'Fetching all remotes', done: 'Fetched all remotes', icon: 'sync' },
      ).then((out) => {
        if (out) this.set({ lastFetch: 'just now' });
      });
      return;
    }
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
    if (this.real()) {
      if (!L.up) {
        this.toast(`${L.name} has no upstream branch to pull from.`, { icon: 'info' });
        return;
      }
      const mode =
        s.pullMode === 'ffonly' ? 'ff-only' : s.pullMode === 'rebase' ? 'rebase' : 'auto';
      void this.run(
        { type: 'pull', mode },
        {
          progress: `Pulling ${L.name} from ${L.up}`,
          done: `Pulled ${L.up} into ${L.name}`,
          icon: 'south',
          undoable: true,
        },
      );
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

  private pushRejected(name: string, detail: string): void {
    this.error(`Push of ${name} was rejected.`, {
      fix: detail || 'Pull first, or force push with lease if you rewrote history on purpose.',
      actions: [
        {
          label: 'Pull',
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
  }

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
    if (this.real()) {
      void this.run(
        { type: 'push', force: false },
        {
          progress: `Pushing ${L.name} to ${L.up}`,
          done: `Pushed ${L.name} to ${L.up}`,
          icon: 'cloud_done',
          onFail: (m) => {
            this.pushRejected(L.name, m);
          },
        },
      );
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
    if (this.real()) {
      void this.run(
        { type: 'push', force: true },
        {
          progress: `Force pushing ${L.name} (with lease)`,
          done: `Force-pushed ${L.name} with lease`,
          icon: 'cloud_done',
        },
      );
      return;
    }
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
    if (this.real()) {
      const remote = this.state.pushRemote;
      void this.run(
        { type: 'push', force: false, setUpstream: { remote, branch: name } },
        {
          progress: `Pushing ${name} → ${remote} (new branch)`,
          done: `Created ${remote}/${name} and set it as upstream`,
          icon: 'cloud_done',
        },
      );
      return;
    }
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
    const n = s.wip.length;
    if (this.real()) {
      void this.run(
        { type: 'stashPush' },
        {
          progress: 'Stashing changes',
          done: `Stashed ${n} files`,
          icon: 'inventory_2',
          undoable: true,
        },
      );
      return;
    }
    const h = headOf(s.commits, s.head);
    if (!h) return;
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
    if (this.real()) {
      void this.run(
        { type: 'stashPop', index: i },
        {
          progress: 'Popping stash',
          done: `Popped "${st.msg}"`,
          icon: 'unarchive',
          undoable: true,
        },
      );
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
      body: `"${st.msg}" will be deleted. Undo (Ctrl+Z) brings it back.`,
      label: 'Drop stash',
      danger: true,
      run: () => {
        if (this.real()) {
          void this.run(
            { type: 'stashDrop', index: i },
            {
              progress: 'Dropping stash',
              done: 'Dropped stash',
              undoable: true,
            },
          );
          return;
        }
        this.mut('drop stash', (s) => ({ stashes: s.stashes.filter((_x, k) => k !== i) }));
        this.toast('Dropped stash', { undo: true });
      },
    });
  };

  // ---------------------------------------------------------------- branches

  /** What `git checkout` should get for a lane, or null when the lane is not a branch. */
  private checkoutTarget(li: number): string | null {
    const L = this.state.lanes[li];
    if (!L) return null;
    if (L.kind === 'merged' || L.kind === 'detached') return null;
    // A remote-only branch: checking out its short name creates the tracking branch.
    if (L.kind === 'remote') return L.name.split('/').slice(1).join('/');
    return L.name;
  }

  checkout = (li: number): void => {
    const s = this.state;
    if (s.rebase) {
      this.toast('Finish or abort the rebase first');
      return;
    }
    if (li === s.head) return;
    if (this.real() && this.checkoutTarget(li) === null) {
      this.toast('That row groups merged history. Pick a commit and use "Create branch here".', {
        icon: 'info',
      });
      return;
    }
    if (s.wip.length) {
      this.set({ modal: 'checkout', coTarget: li });
      return;
    }
    const name = s.lanes[li]?.name ?? '';
    if (this.real()) {
      this.checkoutBranch(this.checkoutTarget(li) ?? name);
      return;
    }
    this.mut(`checkout ${name}`, () => ({ head: li }));
    this.toast(`Checked out ${name}`, { undo: true, icon: 'fork_right' });
  };

  /** Checks out a branch by name (real repositories). */
  checkoutBranch = (name: string, policy: 'refuse' | 'autostash' = 'refuse'): void => {
    if (!this.real()) return;
    void this.run(
      { type: 'checkout', target: name, policy },
      {
        progress: `Checking out ${name}`,
        done: `Checked out ${name}`,
        icon: 'fork_right',
        undoable: true,
      },
    );
  };

  /** Checks out a commit (detached HEAD) in a real repository. */
  checkoutCommit = (id: string): void => {
    if (!this.real()) {
      this.toast(`Checked out ${sha(id)} (detached HEAD)`, { undo: true });
      return;
    }
    void this.run(
      { type: 'checkout', target: id, detach: true },
      {
        progress: `Checking out ${sha(id)}`,
        done: `Checked out ${sha(id)} (detached HEAD)`,
        icon: 'fork_right',
        undoable: true,
      },
    );
  };

  /** Deletes a local branch of a real repository (asks first). */
  deleteBranch = (name: string): void => {
    this.confirm({
      title: `Delete ${name}?`,
      body: `The local branch ${name} is deleted; its remote branch stays. Undo (Ctrl+Z) restores it.`,
      label: 'Delete branch',
      danger: true,
      run: () => {
        void this.run(
          { type: 'deleteBranch', name, force: true },
          {
            progress: `Deleting ${name}`,
            done: `Deleted ${name}`,
            undoable: true,
          },
        );
      },
    });
  };

  copyText = (text: string, what: string): void => {
    try {
      void navigator.clipboard.writeText(text).catch(() => undefined);
    } catch {
      // Clipboard access can be denied; the toast still says what was copied.
    }
    this.toast(`Copied ${what}`, { icon: 'content_copy' });
  };

  doCheckout = (mode: 'stash' | 'bring'): void => {
    const li = this.state.coTarget;
    if (li === null) return;
    const name = this.state.lanes[li]?.name ?? '';
    this.set({ modal: null });
    if (this.real()) {
      const target = this.checkoutTarget(li) ?? name;
      if (mode === 'bring') {
        this.checkoutBranch(target, 'autostash');
        return;
      }
      void this.run({ type: 'stashPush' }, { progress: 'Stashing changes' }).then((out) => {
        if (out) this.checkoutBranch(target);
      });
      return;
    }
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
    if (this.real()) {
      void this.run(
        { type: 'createBranch', name, at, checkout: false },
        {
          progress: `Creating ${name}`,
          done: `Created ${name} at ${sha(at)}`,
          icon: 'fork_right',
          undoable: true,
        },
      );
      return;
    }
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
    const srcName = s.lanes[src]?.name ?? '';
    const dstName = s.lanes[dst]?.name ?? '';
    if (this.real()) {
      if (dst !== s.head) {
        this.toast(`Check out ${dstName} first: a merge goes into the checked-out branch.`, {
          icon: 'info',
        });
        return;
      }
      void this.run(
        { type: 'merge', source: srcName },
        {
          progress: `Merging ${srcName} into ${dstName}`,
          done: `Merged ${srcName} into ${dstName}`,
          icon: 'call_merge',
          undoable: true,
        },
      );
      return;
    }
    const a = headOf(s.commits, dst);
    const b = headOf(s.commits, src);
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
    const srcName = s.lanes[src]?.name ?? '';
    const dstName = s.lanes[dst]?.name ?? '';
    if (this.real()) {
      if (src !== s.head) {
        this.toast(`Check out ${srcName} first: rebase moves the checked-out branch.`, {
          icon: 'info',
        });
        return;
      }
      void this.run(
        { type: 'rebase', onto: dstName },
        {
          progress: `Rebasing ${srcName} onto ${dstName}`,
          done: `Rebased ${srcName} onto ${dstName}`,
          icon: 'alt_route',
          undoable: true,
        },
      );
      return;
    }
    if (src === LANE.crlf && dst === LANE.main) {
      this.startConflictRebase();
      return;
    }
    const onto = headOf(s.commits, dst);
    if (!onto) return;
    this.mut(`rebase ${srcName} onto ${dstName}`, (s2) => ({
      commits: replayLane(s2.commits, src, onto.id, laneCommits(s2.commits, src)),
      lanes: s2.lanes.map((l, i) => (i === src ? { ...l, behind: 0 } : l)),
    }));
    this.toast(`Rebased ${srcName} onto ${dstName}`, { undo: true, icon: 'alt_route' });
  };

  /** The scripted rebase of fix/crlf-diff onto main, which stops on a conflict in its last commit. */
  startConflictRebase = (): void => {
    const s = this.state;
    if (s.rebase || this.real()) return;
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

  /** Continue / Skip / Abort of a real repository's merge, rebase, cherry-pick or revert. */
  sequencer = (step: 'continue' | 'skip' | 'abort'): void => {
    const label = { continue: 'Continuing', skip: 'Skipping commit', abort: 'Aborting' }[step];
    const done = {
      continue: 'Continued',
      skip: 'Skipped the commit',
      abort: 'Aborted — back where you started',
    }[step];
    void this.run({ type: step }, { progress: label, done, undoable: step !== 'abort' });
  };

  continueRebase = (): void => {
    if (this.real()) {
      this.sequencer('continue');
      return;
    }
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
    if (this.real()) {
      this.sequencer('abort');
      return;
    }
    const rb = this.state.rebase;
    if (!rb) return;
    this.set({ ...rb.snap, rebase: null, bottom: 'diff' });
    this.toast('Rebase aborted — fix/crlf-diff is back where it was', { icon: 'undo' });
  };

  skipRebase = (): void => {
    if (this.real()) {
      this.sequencer('skip');
      return;
    }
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
    if (this.real()) {
      this.notConnected('Interactive rebase');
      return;
    }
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
    if (!c) return;
    if (this.real()) {
      void this.run(
        { type: 'cherryPick', oid: id },
        {
          progress: `Cherry-picking ${sha(id)}`,
          done: `Cherry-picked "${c.msg}" onto ${s.lanes[s.head]?.name ?? ''}`,
          undoable: true,
        },
      );
      return;
    }
    const h = headOf(s.commits, s.head);
    if (!h) return;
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
        if (this.real()) {
          void this.run(
            { type: 'revert', oid: id },
            {
              progress: `Reverting ${sha(id)}`,
              done: `Reverted "${c.msg}"`,
              undoable: true,
            },
          );
          return;
        }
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
    if (this.real()) {
      this.notConnected('Dropping a commit');
      return;
    }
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
    const label = mode.charAt(0).toUpperCase() + mode.slice(1);
    this.set({ modal: null });
    if (this.real()) {
      void this.run(
        { type: 'reset', oid: t.id, mode },
        {
          progress: `${label} reset to ${sha(t.id)}`,
          done: `${label} reset ${s.lanes[s.head]?.name ?? ''} to ${sha(t.id)}`,
          icon: 'restart_alt',
          undoable: true,
        },
      );
      return;
    }
    const gone = this.resetLost(t);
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
    if (this.real()) {
      this.notConnected('Pull requests');
      return;
    }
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
    if (this.real()) {
      this.notConnected('Pull requests');
      return;
    }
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
    if (this.bridge) {
      this.set({ modal: null });
      this.notConnected('Cloning');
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
                this.activateTab(0);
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
    if (this.state.modal === 'credential') {
      void this.respondCredential(null);
      return;
    }
    this.set({ modal: null, confirm: null });
  };

  closeMenus = (): void => {
    const s = this.state;
    if (s.ctx || s.pullMenu || s.drop) this.set({ ctx: null, pullMenu: false, drop: null });
  };

  closeAllOverlays = (): boolean => {
    const s = this.state;
    if (s.palette || s.modal || s.confirm || s.ctx || s.drop || s.pullMenu) {
      if (s.modal === 'credential') void this.respondCredential(null);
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
    const s = this.state;
    const cur = s.tabs[s.active];
    if (cur) this.slices.set(cur.id, pickSlice(s));
    this.set({
      tabs: [...s.tabs, { id: `start:${++this.seq}`, name: 'New tab', kind: 'start' }],
      active: s.tabs.length,
      ...emptySlice(),
    });
    void this.loadRecents();
  };

  closeTab = (i: number): void => {
    const s = this.state;
    const tab = s.tabs[i];
    if (!tab) return;
    if (s.tabs.length === 1) {
      // The last tab becomes a start tab (desktop) or stays (demo).
      if (!this.bridge) return;
      if (tab.repoId !== undefined) void this.bridge.close(tab.repoId);
      this.set({
        tabs: [{ id: `start:${++this.seq}`, name: 'New tab', kind: 'start' }],
        active: 0,
        ...emptySlice(),
      });
      return;
    }
    if (tab.repoId !== undefined && this.bridge) void this.bridge.close(tab.repoId);
    this.slices.delete(tab.id);
    if (i === s.active) {
      const next = i < s.tabs.length - 1 ? i + 1 : i - 1;
      const target = s.tabs[next];
      const restored = target ? this.slices.get(target.id) : undefined;
      if (target) this.slices.delete(target.id);
      this.set({
        tabs: s.tabs.filter((_t, k) => k !== i),
        active: next > i ? i : next,
        ...(restored ?? {}),
      });
      return;
    }
    this.set({
      tabs: s.tabs.filter((_t, k) => k !== i),
      active: s.active > i ? s.active - 1 : s.active,
    });
  };

  openTerminal = (): void => {
    const r = this.real();
    if (r && this.bridge) {
      void this.bridge.openTerminal(r.path).then((res) => {
        if (res.ok) this.toast(`Opened ${r.path} in your terminal`, { icon: 'terminal' });
        else this.error(res.error.message);
      });
      return;
    }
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
    if (this.real()) {
      if (this.state.repo?.complete) {
        this.toast('The whole history is already loaded');
        return;
      }
      const limit = this.state.loaded + LOAD_STEP;
      void this.refresh(limit).then(() => {
        this.toast(`Loaded ${this.state.loaded.toLocaleString('en-US')} commits`);
      });
      return;
    }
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
    const real = this.real() !== null;
    const item = (section: string, label: string, keys: string, run: () => void): PaletteItem => ({
      section,
      label,
      keys,
      run,
    });
    const demoOnly = real
      ? []
      : [
          item('Commands', 'Rebase fix/crlf-diff onto main', '', this.startConflictRebase),
          item('Commands', 'Interactive rebase feature/graph-minimap onto develop', '', () => {
            this.openInteractiveRebase(LANE.minimap, LANE.develop);
          }),
          item('Commands', 'Create pull request…', '', () => {
            this.openModal('pr');
          }),
        ];
    const repos = s.tabs
      .map((t, i) => ({ t, i }))
      .filter(({ t }) => t.kind !== 'start')
      .map(({ t, i }) =>
        item('Repositories', t.name, i < 9 ? `Ctrl ${i + 1}` : '', () => {
          this.activateTab(i);
        }),
      );
    const branches = real
      ? (s.repo?.branches ?? []).map((b) =>
          item('Branches', `Checkout ${b.name}`, '', () => {
            this.checkoutBranch(b.name);
          }),
        )
      : s.lanes.map((l, i) =>
          item('Branches', `Checkout ${l.name}`, '', () => {
            this.checkout(i);
          }),
        );
    return [
      item('Commands', 'Open repository…', 'Ctrl O', () => {
        void this.pickRepository();
      }),
      item('Commands', 'Fetch all remotes', 'Ctrl Shift F', this.fetch),
      item('Commands', 'Pull', 'Ctrl Shift L', this.pull),
      item('Commands', 'Push', 'Ctrl Shift P', this.push),
      item('Commands', 'Stage all and commit', 'Ctrl Shift Enter', () => {
        this.stageAll();
        this.set({ sel: WIP });
      }),
      item('Commands', 'Stash all changes', '', this.stash),
      item('Commands', 'Pop latest stash', '', this.popTop),
      ...demoOnly,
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
      ...branches,
      ...s.wip.map((f) =>
        item('Files', f.p, '', () => {
          this.set({ sel: WIP, selFile: { p: f.p, s: f.s, src: 'wip' }, bottom: 'diff' });
          void this.loadDiff();
        }),
      ),
      ...repos,
      ...(real
        ? []
        : [
            item('Worktrees', '../git-averse-demo-oauth · feature/oauth-login', '', () => {
              this.toast('Opened worktree in a new tab');
            }),
            item('Profiles', 'Switch profile: Work', '', () => {
              this.toast('Switched to profile Work');
            }),
          ]),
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
    for (const off of this.unsubscribe.splice(0)) off();
    this.listeners.clear();
  }
}
