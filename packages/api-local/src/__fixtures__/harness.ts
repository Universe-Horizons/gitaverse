/**
 * Integration harness: a real temporary repository (isolated git environment), a session on the
 * test CLI engine, the full command pipeline with the local handlers, and the local services
 * (the application package's own harness, rebuilt on its public exports).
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
  type LocalServices,
} from '@git-averse/application';
import {
  createTestSession,
  nodeFileSystem,
  type TestSession,
} from '@git-averse/application-testing';
import type { ObservableState, Repo, RepoFixtureBuilder } from '@git-averse/git-fixtures';
import type { ClockPort } from '@git-averse/ports';
import { InMemoryDocumentStore } from '@git-averse/testing';

import { cliEngine, type GitRunner } from './cli-engine.js';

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

/** Git through the fixture repository's isolated environment. */
export function runnerOf(repo: Repo): GitRunner {
  return (args, o) =>
    repo.git(args, {
      cwd: o.cwd,
      expectFail: true,
      ...(o.stdin === undefined ? {} : { stdin: o.stdin }),
    });
}

/** A wired pipeline on one repository. */
export interface LocalStack {
  readonly repo: Repo;
  readonly session: TestSession;
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  readonly registry: CommandRegistry;
  readonly services: LocalServices;
  readonly engine: ReturnType<typeof cliEngine>;
  /** Observable state without our own refs (`refs/git-averse/*`). */
  state(): Promise<ObservableState>;
  abs(rel: string): string;
  dispose(): Promise<void>;
}

/** Drops `refs/git-averse/*` (the undo chain moves with every snapshot). */
export function visible(s: ObservableState): ObservableState {
  const refs: Record<string, string> = {};
  for (const [k, v] of Object.entries(s.refs)) if (!k.startsWith('refs/git-averse/')) refs[k] = v;
  return { ...s, refs };
}

/** Builds the repository and wires everything. */
export async function openLocal(builder: RepoFixtureBuilder): Promise<LocalStack> {
  const repo = await builder.build();
  const engine = cliEngine(runnerOf(repo));
  const store = new InMemoryDocumentStore();
  const registry = new CommandRegistry();
  for (const h of localHandlers({ fs: nodeFileSystem })) registry.register(h);
  const snapshots = new SnapshotStore(realClock, {
    backup: new UndoBackupStrategy(nodeFileSystem),
  });
  const session = await createTestSession({ engine, repo, store });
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
    init: { discovery: engine.discovery, clock: realClock },
  });
  return {
    repo,
    session,
    executor,
    journal,
    registry,
    services,
    engine,
    state: async () => visible(await repo.state()),
    abs: (rel) => join(repo.path, rel),
    async dispose() {
      await session.dispose();
      await repo.dispose();
    },
  };
}
