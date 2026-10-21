/**
 * Unit-test rig: the real command pipeline (executor, registry, services, lock, events) over an
 * in-memory repository, with a recording fake handler registered for every command kind. A test
 * sees exactly the parameters the services built from a method call, and scripts what the
 * handler does (emit output, fail, wait).
 */
import { z } from 'zod';

import {
  ApiClient,
  ApiServer,
  InProcessTransport,
  defaultApiLimits,
  readMethods,
} from '@git-averse/api';
import {
  CommandExecutor,
  CommandRegistry,
  SigningService,
  SnapshotStore,
  UndoJournal,
  commandKinds,
  createLocalServices,
  type CommandContext,
  type CommandHandler,
  type CommandKind,
  type JournalEntry,
} from '@git-averse/application';
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { GpgPort, RepositoryDiscoveryPort, WriteEngine } from '@git-averse/ports';
import {
  FakeEnv,
  InMemoryDocumentStore,
  InMemoryFileSystem,
  RecordingLogger,
  scenarioBuilder,
  scriptedPort,
  type ScenarioData,
} from '@git-averse/testing';

import { localMethods } from '../methods.js';
import type { CoreEvents, CoreMethods } from '../schemas.js';

/** A command a fake handler executed. */
export interface Executed {
  readonly type: CommandKind;
  readonly params: unknown;
}

/** What a test scripts for the handlers. */
export interface HandlerScript {
  /** Runs inside the handler (inside the write lock); may emit output or progress. */
  onExecute?: (ctx: CommandContext, executed: Executed) => AsyncResult<unknown> | undefined;
}

/** The fake journal: what the unit tests need of `UndoJournal`. */
export interface FakeJournal {
  entries: JournalEntry[];
  readonly calls: { readonly method: string; readonly args: readonly unknown[] }[];
}

/** The booted unit rig. */
export interface UnitRig {
  readonly session: TestSession;
  readonly executed: Executed[];
  readonly script: HandlerScript;
  readonly journal: FakeJournal;
  readonly gpg: ReturnType<typeof scriptedPort<GpgPort>>;
  readonly fs: InMemoryFileSystem;
  readonly server: ApiServer;
  readonly client: ApiClient<CoreMethods, CoreEvents>;
  readonly repoId: string;
  readonly registry: CommandRegistry;
  readonly executor: CommandExecutor;
  readonly events: { readonly name: string; readonly payload: unknown }[];
  /** Another connection that did not open the repository. */
  connect(): ApiClient<CoreMethods, CoreEvents>;
  dispose(): Promise<void>;
}

function fakeHandler(
  type: CommandKind,
  executed: Executed[],
  script: HandlerScript,
): CommandHandler {
  return {
    type,
    kind: 'local',
    undoable: false,
    cancellable: 'queued-only',
    // The fake accepts any parameters: the wire schemas and the services are what is under test.
    schema: z.unknown(),
    describe: () => ({ key: `test.${type}`, fallback: `Test ${type}` }),
    touches: () => [],
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: () => Promise.resolve(ok([])),
    async execute(ctx, params) {
      const e: Executed = { type, params };
      executed.push(e);
      const scripted = script.onExecute?.(ctx, e);
      if (scripted !== undefined) return scripted;
      return ok({ type, params });
    },
  };
}

const maybe = <T>(r: Result<T>): Promise<Result<T>> => Promise.resolve(r);

/** Options of {@link bootUnit}. */
export interface UnitOptions {
  /** Scripted write ports to install on the session engine (worktree, hooks, ...). */
  readonly write?: Partial<WriteEngine>;
  /** Repository data (default: one commit with `a.txt` and `src/x.ts`). */
  readonly data?: ScenarioData;
  /** What `init.create` calls (default: rejects, init is not part of most unit tests). */
  readonly discovery?: Pick<RepositoryDiscoveryPort, 'init'>;
}

/** Boots the rig. */
export async function bootUnit(o: UnitOptions = {}): Promise<UnitRig> {
  const data =
    o.data ??
    scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n', 'src/x.ts': 'x\n' } })
      .build();
  const session = await createTestSession({
    readModel: data,
    ...(o.write === undefined ? {} : { write: o.write }),
  });
  const executed: Executed[] = [];
  const script: HandlerScript = {};
  const registry = new CommandRegistry();
  for (const kind of commandKinds) registry.register(fakeHandler(kind, executed, script));

  const store = new InMemoryDocumentStore();
  const fs = new InMemoryFileSystem();
  const realJournal = new UndoJournal(store, session.clock, fs);
  const executor = new CommandExecutor({
    registry,
    journal: realJournal,
    snapshots: new SnapshotStore(session.clock),
    clock: session.clock,
    logger: session.logger,
    metrics: session.metrics,
    fs,
  });
  const services = createLocalServices({
    executor,
    fs,
    init: {
      discovery: o.discovery ?? {
        init: () => Promise.reject(new Error('init is not part of this unit test')),
      },
      clock: session.clock,
    },
  });
  const gpg = scriptedPort<GpgPort>('gpg');
  const signing = new SigningService({ gpg, fs, env: new FakeEnv(), executor });

  const journal: FakeJournal = { entries: [], calls: [] };
  const fakeJournal = {
    load: (...args: unknown[]) => {
      journal.calls.push({ method: 'load', args });
      return maybe(ok(journal.entries));
    },
    undo: (...args: unknown[]) => {
      journal.calls.push({ method: 'undo', args });
      return maybe(ok({ opId: 'u1', value: entryOrThrow(journal.entries.at(-1)), warnings: [] }));
    },
    redo: (...args: unknown[]) => {
      journal.calls.push({ method: 'redo', args });
      return maybe(ok({ opId: 'r1', value: entryOrThrow(journal.entries.at(-1)), warnings: [] }));
    },
    prune: (...args: unknown[]) => {
      journal.calls.push({ method: 'prune', args });
      return maybe(ok(undefined));
    },
    // Only the four methods `localMethods` calls are needed.
  } as unknown as UndoJournal;

  const logger = new RecordingLogger();
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: session.registry,
        clock: session.clock,
        logger,
        app: { version: '0.2.0-unit' },
      }),
      localMethods({
        executor,
        registry,
        journal: fakeJournal,
        services,
        signing,
        sessions: session.registry,
      }),
    ],
    logger,
    clock: session.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const clients: ApiClient<CoreMethods, CoreEvents>[] = [];
  const connect = (): ApiClient<CoreMethods, CoreEvents> => {
    const [c, s] = InProcessTransport.pair();
    server.attach(s);
    const client = new ApiClient<CoreMethods, CoreEvents>(c);
    clients.push(client);
    return client;
  };
  const client = connect();
  const events: { name: string; payload: unknown }[] = [];
  for (const name of [
    'op.started',
    'op.output',
    'op.progress',
    'op.finished',
    'journal.changed',
  ] as const) {
    client.on(name, (payload: unknown) => events.push({ name, payload }));
  }
  const opened = await client.call('repos.open', { path: '/repo' });
  if (!opened.ok) throw new Error(`repos.open failed: ${opened.error.code}`);
  return {
    session,
    executed,
    script,
    journal,
    gpg,
    fs,
    server,
    client,
    repoId: opened.value.repoId,
    registry,
    executor,
    events,
    connect,
    dispose: async () => {
      for (const c of clients) c.dispose();
      await server.dispose();
      await session.dispose();
    },
  };
}

function entryOrThrow(entry: JournalEntry | undefined): JournalEntry {
  if (entry === undefined) throw new Error('the fake journal has no entry (seed journal.entries)');
  return entry;
}
