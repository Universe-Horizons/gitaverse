/**
 * `openLocalStack`: the integration stack of the local operations (M-18 pipeline, M-19 handlers,
 * M-20 services) on a real temporary repository and the real git engine ({@link
 * realGitEngineFactory}). Shared by the integration tests of `application` (local/) and
 * `api-local`, which used to keep their own copies of this harness and of a test-only engine.
 */
import { join } from 'node:path';

import {
  CommandExecutor,
  CommandRegistry,
  SnapshotStore,
  UndoBackupStrategy,
  UndoJournal,
  createLocalServices,
  localHandlers,
  type CommandResult as PipelineResult,
  type LocalCommandKind,
  type LocalCommandParams,
  type LocalServices,
} from '@git-averse/application';
import type { ObservableState, Repo } from '@git-averse/git-fixtures';
import type { AsyncResult } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';
import { InMemoryDocumentStore } from '@git-averse/testing';

import { realGitEngineFactory, type RealGitEngineFactory } from './git-engine.js';
import { nodeFileSystem } from './node-fs.js';
import { createTestSession, type TestSession } from './test-session.js';

/** Wall-clock `ClockPort` for real repositories. */
export const realClock: ClockPort = {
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

/** Anything that builds a fixture repository (a `RepoFixtureBuilder` fits). */
export interface RepoBuilder {
  build(): Promise<Repo>;
}

/** A wired pipeline on one repository. */
export interface LocalStack {
  readonly repo: Repo;
  readonly session: TestSession;
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  readonly registry: CommandRegistry;
  readonly services: LocalServices;
  /** The real engine stack; `engines.engine()` gives a standalone engine. */
  readonly engines: RealGitEngineFactory;
  /** The session's engine (all read and write ports). */
  readonly engine: TestSession['engine'];
  run<K extends LocalCommandKind>(
    type: K,
    params: LocalCommandParams[K],
  ): AsyncResult<PipelineResult>;
  undo(): ReturnType<UndoJournal['undo']>;
  redo(): ReturnType<UndoJournal['redo']>;
  /** Observable state without our own refs (`refs/git-averse/*`). */
  state(): Promise<ObservableState>;
  /** Opens another session (a linked worktree) on the same pipeline. */
  openAt(path: string): Promise<TestSession>;
  abs(rel: string): string;
  dispose(): Promise<void>;
}

/** Drops `refs/git-averse/*` (the undo chain moves with every snapshot). */
export function visibleState(s: ObservableState): ObservableState {
  const refs: Record<string, string> = {};
  for (const [k, v] of Object.entries(s.refs)) if (!k.startsWith('refs/git-averse/')) refs[k] = v;
  return { ...s, refs };
}

/** Builds the repository and wires everything on the real git engine. */
export async function openLocalStack(builder: RepoBuilder): Promise<LocalStack> {
  const repo = await builder.build();
  let engines: RealGitEngineFactory;
  try {
    engines = await realGitEngineFactory(repo);
  } catch (e: unknown) {
    await repo.dispose();
    throw e;
  }
  const store = new InMemoryDocumentStore();
  const registry = new CommandRegistry();
  for (const h of localHandlers({ fs: nodeFileSystem })) registry.register(h);
  const snapshots = new SnapshotStore(realClock, {
    backup: new UndoBackupStrategy(nodeFileSystem),
  });
  const sessions: TestSession[] = [];
  const session = await createTestSession({ engineFactory: engines, repo, store });
  sessions.push(session);
  const journal = new UndoJournal(store, realClock, nodeFileSystem, { logger: session.logger });
  const executor = new CommandExecutor({
    registry,
    journal,
    snapshots,
    clock: realClock,
    logger: session.logger,
    metrics: session.metrics,
    fs: nodeFileSystem,
  });
  const services = createLocalServices({
    executor,
    fs: nodeFileSystem,
    init: { discovery: session.engine.discovery, clock: realClock },
  });
  return {
    repo,
    session,
    executor,
    journal,
    registry,
    services,
    engines,
    engine: session.engine,
    run: (type, params) => executor.run(session, { type, params }),
    undo: () => journal.undo(session, executor),
    redo: () => journal.redo(session, executor),
    state: async () => visibleState(await repo.state()),
    async openAt(path) {
      // createTestSession discovers `path` and reads `state()` of the repository it is given.
      const view = {
        path,
        state: () => repo.state(),
        dispose: () => Promise.resolve(),
      } as unknown as Repo;
      const other = await createTestSession({ engineFactory: engines, repo: view, store });
      sessions.push(other);
      return other;
    },
    abs: (rel) => join(repo.path, rel),
    async dispose() {
      for (const s of sessions.reverse()) await s.dispose();
      await engines.dispose();
      await repo.dispose();
    },
  };
}
