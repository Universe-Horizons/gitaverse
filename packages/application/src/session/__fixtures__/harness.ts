/**
 * Unit-test harness: a real session (lock, caches, generations, refresh) over fakes.
 */
import {
  unsafeRepoId,
  unsafeRepoPath,
  type RepositoryInfo,
  type StatusEntry,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import { ByteBudget, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { GitEngine, RefUpdatePort, StatusOptions } from '@git-averse/ports';
import {
  scenarioBuilder,
  FakeClock,
  FakeMetrics,
  InMemoryFileSystem,
  InMemoryReadModel,
  RecordingLogger,
} from '@git-averse/testing';

import { GenerationClock } from '../generation-clock.js';
import { RefreshScheduler, type RefreshSchedulerOptions } from '../refresh-scheduler.js';
import { SessionRepoLock } from '../repo-lock.js';
import { SessionImpl, type RepoEventMap, type SessionVisibility } from '../repository-session.js';
import { SessionCaches } from '../session-caches.js';

/** RepositoryInfo for a POSIX test repository at `root`. */
export function makeInfo(
  o: {
    root?: string;
    id?: string;
    gitDir?: string;
    commonDir?: string;
    bare?: boolean;
    shallow?: boolean;
  } = {},
): RepositoryInfo {
  const root = o.root ?? '/repo';
  const commonDir = o.commonDir ?? `${root}/.git`;
  return {
    id: unsafeRepoId(o.id ?? 'scenario-repo'),
    worktree: o.bare === true ? null : unsafeRepoPath(root),
    gitDir: unsafeRepoPath(o.gitDir ?? commonDir),
    commonDir: unsafeRepoPath(commonDir),
    isBare: o.bare === true,
    isShallow: o.shallow === true,
    objectFormat: 'sha1',
  };
}

/** Seeds a minimal git dir layout into `fs`. */
export function seedGitDir(fs: InMemoryFileSystem, gitDir = '/repo/.git'): void {
  fs.seed({
    [`${gitDir}/HEAD`]: 'ref: refs/heads/main\n',
    [`${gitDir}/index`]: 'DIRC-index-v1',
    [`${gitDir}/refs/heads/main`]: `${'a'.repeat(40)}\n`,
    [`${gitDir}/config`]: '[core]\n',
  });
}

/** An untracked status entry. */
export function untracked(path: string): StatusEntry {
  return {
    // Test paths are plain relative names.
    path: path as StatusEntry['path'],
    index: '?',
    worktree: '?',
    modes: { head: '000000', index: '000000', worktree: '100644' },
    pathLossy: false,
  };
}

/** Wraps a read model as a full `GitEngine` (dispose counted). */
export function engineOf(
  model: InMemoryReadModel,
  extra: Partial<GitEngine> = {},
): GitEngine & { readonly disposed: () => number } {
  let disposed = 0;
  return {
    capabilities: model.capabilities,
    discovery: model.discovery,
    graph: model.graph,
    log: model.log,
    refs: model.refs,
    status: model.status,
    diff: model.diff,
    blob: model.blob,
    history: model.history,
    config: model.config,
    ...extra,
    dispose: () => {
      disposed++;
      return Promise.resolve();
    },
    disposed: () => disposed,
  };
}

export interface HarnessOptions {
  readonly visibility?: SessionVisibility;
  readonly refresh?: Partial<RefreshSchedulerOptions>;
  /** Fake-clock milliseconds every status read takes. */
  readonly statusDelayMs?: number;
  readonly refUpdate?: RefUpdatePort;
  readonly info?: RepositoryInfo;
  readonly start?: boolean;
}

export interface RecordedEvent<K extends keyof RepoEventMap = keyof RepoEventMap> {
  readonly type: K;
  readonly event: RepoEventMap[K];
}

/** A session with every collaborator faked, events recorded. */
export async function makeHarness(o: HarnessOptions = {}) {
  const clock = new FakeClock();
  const fs = new InMemoryFileSystem({ clock });
  const info = o.info ?? makeInfo();
  seedGitDir(fs, info.gitDir);
  const logger = new RecordingLogger();
  const metrics = new FakeMetrics();
  const data = scenarioBuilder({ path: '/repo' })
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .build();
  const model = new InMemoryReadModel(data);
  let statusCalls = 0;
  const statusPort = {
    status: async (
      repo: RepositoryInfo,
      opts: StatusOptions,
      co?: CallOptions,
    ): AsyncResult<WorkingTreeStatus> => {
      statusCalls++;
      if (o.statusDelayMs !== undefined && o.statusDelayMs > 0) {
        await new Promise<void>((resolve) => {
          clock.setTimeout(resolve, o.statusDelayMs ?? 0);
        });
      }
      return model.status.status(repo, opts, co);
    },
  };
  const engine = engineOf(model, {
    status: statusPort,
    ...(o.refUpdate === undefined ? {} : { refUpdate: o.refUpdate }),
  });
  const generations = new GenerationClock();
  const budget = new ByteBudget(1_000_000);
  const caches = new SessionCaches(generations, budget.reserve('s', 1));
  const lock = new SessionRepoLock({ clock, metrics, logger });
  let disposeHooks = 0;
  const session = new SessionImpl({
    id: info.id,
    info,
    engine,
    lock,
    caches,
    generations,
    logger,
    visibility: o.visibility ?? 'visible',
    onDispose: () => {
      disposeHooks++;
      return Promise.resolve();
    },
  });
  const refresh = new RefreshScheduler(
    session,
    { clock, fs, logger },
    { minWaitMs: 150, maxWaitMs: 2000, idleRefreshIndexMs: 0, ...o.refresh },
  );
  session.attachRefresh(refresh);
  const events: RecordedEvent[] = [];
  for (const type of [
    'repo.changed',
    'repo.degraded',
    'refresh.failed',
    'repo.visibilityChanged',
  ] as const) {
    session.events.on(type, (event: RepoEventMap[typeof type]) => {
      events.push({ type, event });
    });
  }
  if (o.start !== false) await refresh.start();
  const changed = (): readonly RepoEventMap['repo.changed'][] =>
    events
      .filter((e) => e.type === 'repo.changed')
      .map((e) => e.event as RepoEventMap['repo.changed']);
  return {
    clock,
    fs,
    info,
    logger,
    metrics,
    model,
    engine,
    generations,
    caches,
    lock,
    session,
    refresh,
    events,
    changed,
    statusCalls: () => statusCalls,
    disposeHooks: () => disposeHooks,
    /** Lets pending promise chains (fs fakes, refresh chain) settle without moving time. */
    settle: async (): Promise<void> => {
      await clock.advance(0);
      for (let i = 0; i < 20; i++) await Promise.resolve();
      await clock.advance(0);
    },
  };
}

export type Harness = Awaited<ReturnType<typeof makeHarness>>;
