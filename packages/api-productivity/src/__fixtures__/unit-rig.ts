/**
 * Unit-test rig: an `ApiServer` with the read group and the productivity group over real
 * in-memory services (settings, profiles, notifications, search, authors, workspaces, terminal
 * over a fake pty) and scripted fakes (blame, working files, Launchpad, WIP), and clients over
 * the in-process transport.
 */
import {
  ApiClient,
  ApiServer,
  InProcessTransport,
  defaultApiLimits,
  readMethods,
} from '@git-averse/api';
import {
  AuthorIndex,
  NotificationService,
  ProfileService,
  SearchIndex,
  SettingsService,
  TerminalService,
  WorkspaceService,
  listProvider,
  type OpenTab,
  type SearchEntry,
  type TabsStore,
} from '@git-averse/application';
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { err, ok, type AppError, type AsyncResult } from '@git-averse/kernel';
import {
  FakeClock,
  InMemoryDocumentStore,
  InMemoryFileSystem,
  RecordingLogger,
  scenarioBuilder,
} from '@git-averse/testing';

import { productivityMethods, type ProductivityServices } from '../methods.js';
import type { ProductivityCoreEvents, ProductivityCoreMethods } from '../schemas.js';

import { FakePtyPort } from './fake-pty.js';
import { FakeBlame, FakeFiles, FakeLaunchpad, FakeSessions, FakeWip } from './fakes.js';

/** In-memory `TabsStore`. */
export class MemoryTabs implements TabsStore {
  tabs: readonly OpenTab[] = [];
  list(): readonly OpenTab[] {
    return this.tabs;
  }
  set(tabs: readonly OpenTab[]): AsyncResult<void> {
    this.tabs = tabs;
    return Promise.resolve(ok(undefined));
  }
}

export type Client = ApiClient<ProductivityCoreMethods, ProductivityCoreEvents>;

/** One received event. */
export interface Received {
  readonly name: string;
  readonly payload: unknown;
}

/** The booted unit rig. */
export interface UnitRig {
  readonly session: TestSession;
  readonly server: ApiServer;
  readonly client: Client;
  readonly repoId: string;
  readonly logger: RecordingLogger;
  readonly clock: FakeClock;
  readonly store: InMemoryDocumentStore;
  readonly fs: InMemoryFileSystem;
  readonly services: Required<ProductivityServices> & {
    readonly settings: SettingsService;
    readonly profiles: ProfileService;
    readonly notifications: NotificationService;
    readonly search: SearchIndex;
    readonly authors: AuthorIndex;
    readonly workspaces: WorkspaceService;
    readonly terminal: TerminalService;
  };
  readonly blame: FakeBlame;
  readonly files: FakeFiles;
  readonly launchpad: FakeLaunchpad;
  readonly wip: FakeWip;
  readonly pty: FakePtyPort;
  readonly workspaceSessions: FakeSessions;
  /** Session ids the bulk fetch fake was called with. */
  readonly fetchLog: string[];
  /** Session ids whose bulk fetch fails. */
  readonly failFetch: Map<string, AppError>;
  /** Events the first client received, in order. */
  readonly events: Received[];
  /** Another connection (it did not open the repository). */
  connect(): { client: Client; events: Received[] };
  dispose(): Promise<void>;
}

export const eventNames = [
  'settings.changed',
  'profile.changed',
  'workspaces.changed',
  'workspaces.bulkProgress',
  'notification.delivered',
  'terminal.opened',
  'terminal.data',
  'terminal.cwd',
  'terminal.resized',
  'terminal.exited',
  'terminal.closed',
] as const;

export interface UnitOptions {
  /** Leave these services out (their methods answer `Unsupported`). */
  readonly omit?: readonly (keyof ProductivityServices)[];
  readonly searchEntries?: readonly SearchEntry[];
}

/** Boots the rig. */
export async function bootUnit(options: UnitOptions = {}): Promise<UnitRig> {
  const data = scenarioBuilder({ path: '/repo' })
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .build();
  const session = await createTestSession({ readModel: data });
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const store = new InMemoryDocumentStore();
  const fs = new InMemoryFileSystem();
  const workspaceSessions = new FakeSessions();
  const pty = new FakePtyPort();
  const fetchLog: string[] = [];
  const failFetch = new Map<string, AppError>();

  const settings = new SettingsService({ store, clock, logger, platform: 'linux' });
  const profiles = new ProfileService({ store, clock, logger, tabs: new MemoryTabs(), settings });
  const notifications = new NotificationService({ settings, clock, logger });
  const search = new SearchIndex({
    clock,
    logger,
    providers: [
      listProvider({
        name: 'test.settings',
        kind: 'setting',
        entries: () =>
          options.searchEntries ?? [
            { kind: 'setting', id: 'ui.theme', label: 'Theme', detail: 'Appearance' },
            { kind: 'setting', id: 'ui.avatars', label: 'Avatars' },
          ],
      }),
      listProvider({
        name: 'test.profiles',
        kind: 'profile',
        entries: () => [{ kind: 'profile', id: 'work', label: 'Work profile' }],
      }),
    ],
  });
  const authors = new AuthorIndex();
  const workspaces = new WorkspaceService({
    store,
    clock,
    logger,
    fs,
    sessions: workspaceSessions,
    fetch: {
      fetch: (session) => {
        fetchLog.push(session.id);
        const failure = failFetch.get(session.id);
        if (failure !== undefined) return Promise.resolve(err(failure));
        return Promise.resolve(ok({ remotes: 'all', updates: [{}, {}], warnings: [] } as never)); // two ref changes
      },
    },
  });
  const terminal = new TerminalService({
    pty,
    shell: { executable: '/bin/sh' },
    clock,
    logger,
    closeGraceMs: 10,
  });
  const blame = new FakeBlame();
  const files = new FakeFiles();
  const launchpad = new FakeLaunchpad();
  const wip = new FakeWip();

  await settings.load();
  await profiles.load();
  await workspaces.load();

  const all: Required<ProductivityServices> = {
    blame,
    search,
    authors,
    settings,
    profiles,
    workspaces,
    launchpad,
    wip,
    files,
    terminal,
    notifications,
  }; // the fakes are structural stand-ins for the services' used members
  const omitted = new Set<string>(options.omit ?? []);
  const services: ProductivityServices = Object.fromEntries(
    Object.entries(all).filter(([k]) => !omitted.has(k)),
  );

  const server = new ApiServer({
    groups: [
      readMethods({
        registry: session.registry,
        clock: session.clock,
        logger,
        app: { version: '0.6.0-unit' },
      }),
      productivityMethods({ services, sessions: session.registry, logger }),
    ],
    logger,
    clock: session.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const clients: Client[] = [];
  const connect = (): { client: Client; events: Received[] } => {
    const [c, s] = InProcessTransport.pair();
    server.attach(s);
    const client = new ApiClient<ProductivityCoreMethods, ProductivityCoreEvents>(c);
    clients.push(client);
    const events: Received[] = [];
    for (const name of eventNames) {
      client.on(name, (payload: unknown) => events.push({ name, payload }));
    }
    return { client, events };
  };
  const first = connect();
  const opened = await first.client.call('repos.open', { path: '/repo' });
  if (!opened.ok) throw new Error(`repos.open failed: ${opened.error.code}`);
  return {
    session,
    server,
    client: first.client,
    repoId: opened.value.repoId,
    logger,
    clock,
    store,
    fs,
    services: all as UnitRig['services'],
    blame,
    files,
    launchpad,
    wip,
    pty,
    workspaceSessions,
    fetchLog,
    failFetch,
    events: first.events,
    connect,
    dispose: async () => {
      for (const c of clients) c.dispose();
      await server.dispose();
      await terminal.dispose();
      settings.dispose();
      profiles.dispose();
      workspaces.dispose();
      await session.dispose();
    },
  };
}

/** Unwraps a result in a test. */
export function must<T>(
  r: { ok: true; value: T } | { ok: false; error: { code: string; message: { fallback: string } } },
): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** The error code of a failed result. */
export function codeOf(r: { ok: boolean; error?: { code: string } }): string {
  if (r.ok) throw new Error('expected an error');
  return r.error?.code ?? '';
}

/** Lets queued microtasks and immediates settle. */
export async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await Promise.resolve();
  await new Promise<void>((resolve) => setImmediate(resolve));
}
