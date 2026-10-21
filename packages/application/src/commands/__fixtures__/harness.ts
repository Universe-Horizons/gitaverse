/**
 * Unit-test harness: a real session from `createTestSession` (registry, lock, refresh) over a
 * `FakeGit`, with the full pipeline (registry, executor, snapshots, backup, journal) wired.
 */
import {
  createTestSession,
  type CommandRunner,
  type TestSession,
} from '@git-averse/application-testing';
import type { Repo } from '@git-averse/git-fixtures';
import type { CallOptions } from '@git-averse/kernel';
import { FakeClock, InMemoryDocumentStore } from '@git-averse/testing';

import { UndoBackupStrategy } from '../backup.js';
import { CommandExecutor } from '../executor.js';
import { neverAborts } from '../internal/abort.js';
import { commandEngine } from '../internal/support.js';
import { UndoJournal } from '../journal.js';
import { CommandRegistry } from '../registry.js';
import { SnapshotStore } from '../snapshot-store.js';
import type { CommandContext, CommandHandler, OpEvents, OutputChunk, Progress } from '../types.js';

import { FakeGit, fakeRoot } from './fake-git.js';
import { sampleHandlers } from './sample-handlers.js';

export interface HarnessOptions {
  readonly handlers?: readonly CommandHandler[];
  /** Register the sample handlers (default true). */
  readonly samples?: boolean;
  readonly store?: InMemoryDocumentStore;
  readonly maxBackupBytes?: number;
  readonly fake?: FakeGit;
  readonly backup?: boolean;
}

export interface Harness {
  readonly fake: FakeGit;
  readonly session: TestSession;
  readonly registry: CommandRegistry;
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  readonly snapshots: SnapshotStore;
  readonly backup: UndoBackupStrategy;
  readonly store: InMemoryDocumentStore;
  readonly clock: FakeClock;
  /** The pipeline as the session's `CommandRunner` (also installed as `session.commands`). */
  readonly runner: CommandRunner;
  /** Every executor event in order, as `[type, payload]`. */
  readonly events: [keyof OpEvents, unknown][];
  /** A context for calling stores directly (as a handler would see it). */
  context(o?: { signal?: AbortSignal }): CommandContext & {
    readonly outputs: OutputChunk[];
    readonly progressed: Progress[];
  };
  dispose(): Promise<void>;
}

/** A `Repo` stand-in for `createTestSession` (it uses `path` and `state()` only). */
function repoOf(fake: FakeGit): Repo {
  const partial = {
    path: fakeRoot,
    state: () => Promise.resolve(fake.observable()),
    dispose: () => Promise.resolve(),
  };
  // createTestSession reads `path` (discovery) and `state()`; the other members are unused.
  return partial as unknown as Repo;
}

export async function makeHarness(opts: HarnessOptions = {}): Promise<Harness> {
  const fake = opts.fake ?? new FakeGit();
  const clock = new FakeClock();
  const store = opts.store ?? new InMemoryDocumentStore();
  const session = await createTestSession({
    engine: fake.engine,
    repo: repoOf(fake),
    fs: fake.fs,
    store,
    clock,
    // M-16's seam: `session.commands` (and the scenario DSL) run through this pipeline. The
    // factory is called lazily, once the executor below exists.
    commands: (s) => ({
      run: (spec, o?: CallOptions) =>
        // The runner's spec is structural (`type: string`); the executor validates the kind.
        executor.run(s, spec as Parameters<CommandExecutor['run']>[1], o),
      undo: (o) => journal.undo(s, executor, o),
      redo: (o) => journal.redo(s, executor, o),
    }),
  });
  const registry = new CommandRegistry();
  if (opts.samples !== false) for (const h of sampleHandlers(fake.fs)) registry.register(h);
  for (const h of opts.handlers ?? []) registry.register(h);
  const backup = new UndoBackupStrategy(fake.fs);
  const snapshots = new SnapshotStore(clock, {
    ...(opts.backup === false ? {} : { backup }),
    ...(opts.maxBackupBytes === undefined ? {} : { maxBackupBytes: opts.maxBackupBytes }),
  });
  const journal = new UndoJournal(store, clock, fake.fs, { logger: session.logger });
  const executor = new CommandExecutor({
    registry,
    journal,
    snapshots,
    clock,
    logger: session.logger,
    metrics: session.metrics,
    fs: fake.fs,
  });
  const events: [keyof OpEvents, unknown][] = [];
  for (const k of [
    'op.started',
    'op.output',
    'op.progress',
    'op.finished',
    'journal.changed',
  ] as const) {
    executor.events.on(k, (e) => events.push([k, e]));
  }
  const runner: CommandRunner = session.commands;
  return {
    fake,
    session,
    registry,
    executor,
    journal,
    snapshots,
    backup,
    store,
    clock,
    runner,
    events,
    context: (o = {}) => {
      const outputs: OutputChunk[] = [];
      const progressed: Progress[] = [];
      return {
        session,
        engine: commandEngine(session.engine),
        signal: o.signal ?? neverAborts,
        output: (c) => outputs.push(c),
        progress: (p) => progressed.push(p),
        logger: session.logger,
        outputs,
        progressed,
      };
    },
    dispose: () => session.dispose(),
  };
}
