/**
 * `createTestSession`: a real `RepositorySession` (registry-built: real lock, caches,
 * generations and refresh scheduler) over fakes or a real engine, with everything recorded.
 */
import { join } from 'node:path';

import {
  RepositoryRegistry,
  ResourceGovernor,
  type EngineFactory,
  type RepoEventMap,
  type RepositorySession,
} from '@git-averse/application';
import type { RepositoryInfo } from '@git-averse/domain';
import type { ObservableState, Repo } from '@git-averse/git-fixtures';
import { ok, type AsyncResult } from '@git-averse/kernel';
import type { FileSystemPort, GitEngine, ProcessSpawnerPort, WriteEngine } from '@git-averse/ports';
import {
  FakeClock,
  FakeFileWatcher,
  FakeMetrics,
  FakeProcessSpawner,
  InMemoryDocumentStore,
  InMemoryFileSystem,
  InMemoryReadModel,
  RecordingLogger,
  scenarioBuilder,
  type ScenarioData,
} from '@git-averse/testing';

import { noCommandRunner, type CommandRunner } from './commands.js';
import { observableStateOfScenario } from './model-state.js';
import { nodeFileSystem } from './node-fs.js';
import {
  RecordedEvents,
  makeSequence,
  recordEngine,
  subscribeAll,
  type RecordedCall,
} from './recorder.js';
import { readModelOfRepo } from './repo-model.js';

/** Options of {@link createTestSession}. */
export interface TestSessionOptions {
  /** Read side served from memory (a model, or plain scenario data). */
  readonly readModel?: InMemoryReadModel | ScenarioData;
  /** Write ports to install (typically `scriptedPort(...)` stubs); merged over the base engine. */
  readonly write?: Partial<WriteEngine>;
  /** Process spawner for engines built on the session (default `FakeProcessSpawner`). */
  readonly spawner?: ProcessSpawnerPort;
  readonly clock?: FakeClock;
  readonly watcher?: FakeFileWatcher;
  readonly store?: InMemoryDocumentStore;
  /** A real temporary repository: supplies the data (when no model is given) and real paths. */
  readonly repo?: Repo;
  /** A ready engine (with `repo`, which supplies the path to discover). */
  readonly engine?: GitEngine;
  /** Extension: an engine factory such as the git CLI engine's (needs `repo`). */
  readonly engineFactory?: EngineFactory;
  /** Extension: file system for the refresh fingerprint (default: real with a real engine). */
  readonly fs?: FileSystemPort;
  /** Extension: command pipeline bound to the session (M-18); default answers `Unsupported`. */
  readonly commands?: (session: TestSession) => CommandRunner;
  /** Extension: runs once, after the session and registry are disposed. */
  readonly onDispose?: () => Promise<void>;
}

/** A repository session plus the fakes it runs on and what it recorded. */
export interface TestSession extends RepositorySession {
  readonly clock: FakeClock;
  readonly watcher: FakeFileWatcher;
  readonly store: InMemoryDocumentStore;
  readonly recorded: {
    readonly events: RecordedEvents;
    readonly calls: readonly RecordedCall[];
  };
  /**
   * Reports `paths` as changed on disk (absolute, or relative to the worktree; paths inside the
   * git dir go to the git-dir watch, others to the worktree watch), lets the debounce elapse on
   * the fake clock and waits for the refresh to settle.
   */
  emitChange(paths: string[]): Promise<void>;
  /** The observable state when the session was opened. */
  readonly stateBefore?: ObservableState;
  /** Also disposes the registry and runs `onDispose`; rejects when that cleanup fails. */
  dispose(): Promise<void>;
  /** Extensions. */
  readonly spawner: ProcessSpawnerPort;
  readonly fs: FileSystemPort;
  readonly logger: RecordingLogger;
  readonly metrics: FakeMetrics;
  readonly registry: RepositoryRegistry;
  readonly readModel: InMemoryReadModel | undefined;
  readonly repo: Repo | undefined;
  readonly commands: CommandRunner;
  /** The current observable state (real repository, or derived from the in-memory scenario). */
  state(): Promise<ObservableState>;
}

const repoEvents = [
  'repo.changed',
  'repo.degraded',
  'refresh.failed',
  'repo.visibilityChanged',
] as const satisfies readonly (keyof RepoEventMap)[];

const refreshOptions = { minWaitMs: 150, maxWaitMs: 2000, idleRefreshIndexMs: 0 } as const;

/**
 * Settling of a refresh that does real file I/O: the longest wait, and the quiet time after
 * which the refresh is taken as finished (real milliseconds).
 */
const realSettle = { maxMs: 5000, quietMs: 50, pollMs: 2 } as const;

/** Unwraps a setup step, failing loudly (test helper). */
async function mustOk<T>(what: string, r: AsyncResult<T>): Promise<T> {
  const result = await r;
  if (!result.ok) {
    throw new Error(
      `createTestSession: ${what}: ${result.error.code} ${result.error.message.fallback}`,
    );
  }
  return result.value;
}

function engineOf(model: InMemoryReadModel): GitEngine {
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
    dispose: () => Promise.resolve(),
  };
}

function seedGitDir(fs: InMemoryFileSystem, info: RepositoryInfo): void {
  const at = (rel: string): string => absolute(info.gitDir, rel);
  fs.seed({
    [at('HEAD')]: 'ref: refs/heads/main\n',
    [at('index')]: 'DIRC-index-v1',
    [at('refs/heads/main')]: `${'a'.repeat(40)}\n`,
    [at('config')]: '[core]\n',
  });
}

function isInside(dir: string, path: string): boolean {
  const norm = (s: string) => s.replace(/\\/g, '/').replace(/\/+$/, '');
  const d = norm(dir);
  const p = norm(path);
  return p === d || p.startsWith(`${d}/`);
}

function absolute(root: string, path: string): string {
  if (path.startsWith('/') || /^[A-Za-z]:[\\/]/.test(path)) return path;
  return root.includes('\\') && !root.includes('/')
    ? `${root}\\${path.replace(/\//g, '\\')}`
    : join(root, path);
}

function needRepo(option: string): Error {
  return new Error(`createTestSession: \`${option}\` needs \`repo\` to find the repository`);
}

/** The engine, its repository and how to observe its state, as resolved from the options. */
interface Resolved {
  readonly factory: EngineFactory;
  readonly info: RepositoryInfo;
  readonly model: InMemoryReadModel | undefined;
  readonly state: () => Promise<ObservableState>;
  /** A real engine without an in-memory model: the refresh fingerprint reads the real files. */
  readonly real: boolean;
}

async function resolveEngine(
  opts: TestSessionOptions,
  record: (engine: GitEngine) => GitEngine,
): Promise<Resolved> {
  const given =
    opts.readModel instanceof InMemoryReadModel
      ? opts.readModel
      : opts.readModel === undefined
        ? undefined
        : new InMemoryReadModel(opts.readModel);
  const fixed = (info: RepositoryInfo, engine: GitEngine): EngineFactory => ({
    discover: () => Promise.resolve(ok(info)),
    create: () => Promise.resolve(ok(record(engine))),
  });
  if (opts.engineFactory !== undefined) {
    const { engineFactory: inner, repo } = opts;
    if (repo === undefined) throw needRepo('engineFactory');
    const info = await mustOk('discover', inner.discover(repo.path));
    const factory: EngineFactory = {
      discover: (path, o) => inner.discover(path, o),
      create: async (i, o) => {
        const created = await inner.create(i, o);
        return created.ok ? ok(record(created.value)) : created;
      },
    };
    return { factory, info, model: given, state: () => repo.state(), real: given === undefined };
  }
  if (opts.engine !== undefined) {
    const { engine, repo } = opts;
    if (repo === undefined) throw needRepo('engine');
    const info = await mustOk('discover', engine.discovery.discover(repo.path));
    return {
      factory: fixed(info, engine),
      info,
      model: given,
      state: () => repo.state(),
      real: given === undefined,
    };
  }
  const model =
    given ??
    (opts.repo === undefined
      ? new InMemoryReadModel(
          scenarioBuilder({ path: '/repo' })
            .commit('a', { files: { 'a.txt': 'a\n' } })
            .build(),
        )
      : await readModelOfRepo(opts.repo));
  const info = model.data.repo;
  return {
    factory: fixed(info, engineOf(model)),
    info,
    model,
    state: () => Promise.resolve(observableStateOfScenario(model.data)),
    real: false,
  };
}

/**
 * Builds a session over fakes (or a real engine).
 *
 * - Data: `readModel`, else `repo`'s snapshot (with the file contents of its commits), else a
 *   one-commit scenario at `/repo`.
 * - The session comes from a real `RepositoryRegistry` (so lock, caches, generations and refresh
 *   are the production ones) running on the fake clock, fake watcher and a fake or real file
 *   system.
 * - `recorded.events` holds `repo.*`/`refresh.failed` events and the lock's
 *   `lock.writeStart`/`lock.writeEnd`; `recorded.calls` every engine port call, in one shared order.
 *
 * Setup defects (no way to find the repository, discovery failure) reject: this is a test helper.
 */
export async function createTestSession(opts: TestSessionOptions = {}): Promise<TestSession> {
  const clock = opts.clock ?? new FakeClock();
  const watcher = opts.watcher ?? new FakeFileWatcher();
  const store = opts.store ?? new InMemoryDocumentStore();
  const spawner = opts.spawner ?? new FakeProcessSpawner({ clock });
  const next = makeSequence();
  const calls: RecordedCall[] = [];
  const events = new RecordedEvents(next);
  const logger = new RecordingLogger();
  const metrics = new FakeMetrics();

  const { factory, info, model, state, real } = await resolveEngine(opts, (engine) =>
    recordEngine({ ...engine, ...opts.write }, calls, next),
  );

  let fs: FileSystemPort;
  if (opts.fs !== undefined) fs = opts.fs;
  else if (real) fs = nodeFileSystem;
  else {
    const mem = new InMemoryFileSystem({ clock, windows: /^[A-Za-z]:[\\/]/.test(info.gitDir) });
    seedGitDir(mem, info);
    fs = mem;
  }

  const governor = new ResourceGovernor(
    { totalBytes: 64 * 1024 * 1024, maxCatFileProcesses: 4, backgroundAfterMs: 60_000 },
    clock,
  );
  const registry = new RepositoryRegistry({
    engineFactory: factory,
    watcher,
    fs,
    clock,
    logger,
    metrics,
    governor,
    refresh: refreshOptions,
  });
  const opened = await registry.open(info.worktree ?? info.gitDir);
  if (!opened.ok) {
    await registry.dispose();
    throw new Error(
      `createTestSession: open: ${opened.error.code} ${opened.error.message.fallback}`,
    );
  }
  const session = opened.value;

  let stateBefore: ObservableState;
  try {
    stateBefore = await state();
  } catch (e: unknown) {
    await registry.dispose();
    throw e;
  }

  subscribeAll<RepoEventMap>(session.events, repoEvents, (type, event) => {
    events.record(type, event);
  });
  session.lock.events.on('writeStart', (e) => {
    events.record('lock.writeStart', e);
  });
  session.lock.events.on('writeEnd', (e) => {
    events.record('lock.writeEnd', e);
  });

  const memoryFs = fs instanceof InMemoryFileSystem ? fs : undefined;
  let changeCounter = 0;
  const emitChange = async (paths: string[]): Promise<void> => {
    const root = info.worktree ?? info.gitDir;
    const gitPaths: string[] = [];
    const treePaths: string[] = [];
    for (const raw of paths) {
      const p = absolute(root, raw);
      if (isInside(info.gitDir, p) || isInside(info.commonDir, p)) gitPaths.push(p);
      else treePaths.push(p);
    }
    if (gitPaths.length > 0) {
      // The refresh scheduler drops a git-dir change whose files look unchanged (an echo of our
      // own write), so an in-memory git dir really changes the files it reports.
      if (memoryFs !== undefined) {
        changeCounter++;
        memoryFs.seed(
          Object.fromEntries(gitPaths.map((p) => [p, `changed ${String(changeCounter)}\n`])),
        );
      }
      watcher.emitGitDir(gitPaths);
    }
    if (treePaths.length > 0) watcher.emitWorktree(treePaths);
    await clock.advance(refreshOptions.maxWaitMs);
    for (let round = 0; round < 2; round++) {
      await clock.advance(0);
      for (let i = 0; i < 20; i++) await Promise.resolve();
    }
    if (memoryFs === undefined) await settleRealRefresh();
  };

  /**
   * Real file system I/O completes in real time: waits until the refresh (events, engine calls,
   * scheduler state) shows no activity for `realSettle.quietMs`.
   */
  const settleRealRefresh = async (): Promise<void> => {
    const activity = (): string =>
      `${String(events.length)}/${String(calls.length)}/${JSON.stringify(session.refresh.stats)}`;
    const quietPolls = Math.ceil(realSettle.quietMs / realSettle.pollMs);
    let last = activity();
    let quiet = 0;
    for (
      let waited = 0;
      waited < realSettle.maxMs && quiet < quietPolls;
      waited += realSettle.pollMs
    ) {
      await new Promise<void>((r) => setTimeout(r, realSettle.pollMs));
      await clock.advance(0);
      const now = activity();
      quiet = now === last ? quiet + 1 : 0;
      last = now;
    }
  };

  const originalDispose = session.dispose.bind(session);
  let disposing: Promise<void> | undefined;
  const dispose = (): Promise<void> => {
    disposing ??= (async () => {
      await originalDispose();
      await registry.dispose();
      await opts.onDispose?.();
    })();
    return disposing;
  };

  let runner: CommandRunner | undefined;
  const extras: Record<string, unknown> = {
    clock,
    watcher,
    store,
    recorded: {
      events,
      get calls(): readonly RecordedCall[] {
        return calls;
      },
    },
    emitChange,
    stateBefore,
    dispose,
    spawner,
    fs,
    logger,
    metrics,
    registry,
    readModel: model,
    repo: opts.repo,
    state,
    get commands(): CommandRunner {
      // Created on first use: the factory receives the finished session.
      runner ??= opts.commands?.(session as TestSession) ?? noCommandRunner;
      return runner;
    },
  };
  for (const key of Object.keys(extras)) {
    Object.defineProperty(session, key, {
      ...Object.getOwnPropertyDescriptor(extras, key),
      enumerable: true,
      configurable: true,
    });
  }
  // The registry's session is a plain extensible object; the properties above complete the
  // `TestSession` shape (checked by the unit tests).
  return session as TestSession;
}
