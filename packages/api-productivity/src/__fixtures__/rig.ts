/**
 * Integration rig: the productivity stack on a real temporary repository (`openLocalStack` of
 * `@git-averse/application-testing`: real git CLI engine and command pipeline) plus the real
 * blame engine (M-41), search index with the branch/tag/file providers, working-file service with
 * its command handler, workspace services with the remote services (local bare remotes), and the
 * in-memory settings, profiles and notification services, served through an `ApiServer` with the
 * read and productivity groups, with a client over each transport. The terminal runs over a fake
 * pty: adapter-pty cannot be imported by this package, and its own tests cover real ptys.
 *
 * The blame port comes from `realBlame` of `@git-averse/application-testing`
 * (`api-productivity` may not import `@git-averse/git-cli-engine` itself).
 */
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { MessageChannel } from 'node:worker_threads';

import {
  ApiClient,
  ApiServer,
  InProcessTransport,
  MessagePortTransport,
  defaultApiLimits,
  readMethods,
  type ClientTransport,
  type ServerTransport,
} from '@git-averse/api';
import {
  AuthorIndex,
  NotificationService,
  ProfileService,
  RefsService,
  SearchIndex,
  SettingsService,
  TerminalService,
  WorkingFileService,
  branchProvider,
  createRemoteServices,
  createWorkspaceServices,
  fileProvider,
  registerWorkingFileHandlers,
  repoProvider,
  tagProvider,
  type RemoteServices,
  type WorkspaceServices,
} from '@git-averse/application';
import {
  nodeFileSystem,
  openLocalStack,
  realBlame,
  realClock,
  realRemoteEngine,
  type LocalStack,
} from '@git-averse/application-testing';
import {
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';
import { InMemoryDocumentStore } from '@git-averse/testing';

import { productivityMethods, type BlameApiPort } from '../methods.js';
import type { ProductivityCoreEvents, ProductivityCoreMethods } from '../schemas.js';

import { FakePtyPort } from './fake-pty.js';
import { eventNames, MemoryTabs, must, type Received } from './unit-rig.js';

interface TransportPair {
  readonly client: ClientTransport;
  readonly server: ServerTransport;
}

/** The transports every flow runs through. */
export const transportKinds = {
  'in-process': (): TransportPair => {
    const [client, server] = InProcessTransport.pair();
    return { client, server };
  },
  'message-port': (): TransportPair => {
    const channel = new MessageChannel();
    return {
      client: new MessagePortTransport(channel.port2),
      server: new MessagePortTransport(channel.port1),
    };
  },
} as const;
export type TransportKind = keyof typeof transportKinds;

function blameFor(engines: LocalStack['engines']): Promise<BlameApiPort> {
  return Promise.resolve(realBlame(engines));
}

/** The booted stack. */
export interface ProductivityRig {
  readonly stack: LocalStack;
  readonly server: ApiServer;
  readonly client: ApiClient<ProductivityCoreMethods, ProductivityCoreEvents>;
  readonly repoId: string;
  readonly remote: RemoteServices;
  readonly workspaces: WorkspaceServices;
  readonly settings: SettingsService;
  readonly search: SearchIndex;
  readonly terminal: TerminalService;
  readonly pty: FakePtyPort;
  /** Other repositories (each with a local bare `origin`) for workspace flows. */
  readonly others: readonly Repo[];
  /** A scratch directory outside the repositories. */
  readonly scratch: string;
  /** Events the client received, in order. */
  readonly events: Received[];
  /** `git` in the main fixture repository, trimmed stdout. */
  git(args: readonly string[]): Promise<string>;
  dispose(): Promise<void>;
}

const dec = new TextDecoder();

/** Boots the stack on the repository of `builder`, with `others` extra repositories. */
export async function bootProductivity(
  env: IsolatedGitEnv,
  builder: RepoFixtureBuilder,
  kind: TransportKind = 'in-process',
  others = 0,
): Promise<ProductivityRig> {
  const stack = await openLocalStack(builder);
  const extra: Repo[] = [];
  for (let i = 0; i < others; i++) {
    extra.push(
      await RepoFixture.in(env)
        .commit(`other${String(i)}`, { files: { [`o${String(i)}.txt`]: 'o\n' } })
        .remote('origin')
        .build(),
    );
  }
  const scratch = await mkdtemp(join(tmpdir(), 'ga-prod-'));
  try {
    const logger = stack.session.logger;
    const blame = await blameFor(stack.engines);

    // Working files: the command handler on the stack's registry and the service on its executor.
    registerWorkingFileHandlers(stack.registry, { fs: nodeFileSystem });
    const files = new WorkingFileService({ executor: stack.executor, fs: nodeFileSystem });

    // Remote services for bulk fetch against local bare remotes.
    const engine = realRemoteEngine(stack.engines);
    const remote = createRemoteServices({
      executor: stack.executor,
      remote: engine.remote,
      clock: realClock,
      logger,
      fs: nodeFileSystem,
      askpass: { start: (h) => engine.startAskpass(h) },
    });
    for (const h of remote.handlers) stack.registry.register(h);

    const store = new InMemoryDocumentStore();
    const registry = stack.session.registry;
    const workspaces = createWorkspaceServices({
      store,
      clock: realClock,
      logger,
      fs: nodeFileSystem,
      sessions: registry,
      fetch: remote.fetch,
      pull: remote.pull,
      pullRequests: {
        list: () => Promise.resolve({ ok: true, value: { items: [], nextCursor: null } }),
      },
      issues: {
        list: () => Promise.resolve({ ok: true, value: { items: [], nextCursor: null } }),
      },
    });
    await workspaces.load();

    const settings = new SettingsService({ store, clock: realClock, logger, platform: 'linux' });
    await settings.load();
    const profiles = new ProfileService({
      store,
      clock: realClock,
      logger,
      tabs: new MemoryTabs(),
      settings,
    });
    await profiles.load();
    const notifications = new NotificationService({ settings, clock: realClock, logger });
    const refs = new RefsService();
    const search = new SearchIndex({
      clock: realClock,
      logger,
      providers: [
        branchProvider(refs),
        tagProvider(refs),
        fileProvider(),
        repoProvider({
          list: () => registry.list(),
          events: { on: (k, fn) => registry.events.on(k, fn) },
        }),
      ],
    });
    const authors = new AuthorIndex();
    const pty = new FakePtyPort();
    const terminal = new TerminalService({
      pty,
      shell: { executable: '/bin/sh' },
      clock: realClock,
      logger,
      closeGraceMs: 20,
    });

    const server = new ApiServer({
      groups: [
        readMethods({
          registry,
          clock: stack.session.clock,
          logger,
          app: { version: '0.6.0-test' },
        }),
        productivityMethods({
          services: {
            blame,
            search,
            authors,
            settings,
            profiles,
            workspaces: workspaces.workspaces,
            launchpad: workspaces.launchpad,
            wip: workspaces.wip,
            files,
            terminal,
            notifications,
          },
          sessions: registry,
          logger,
        }),
      ],
      logger,
      clock: stack.session.clock,
      limits: defaultApiLimits,
      validateResults: true,
    });
    const pair = transportKinds[kind]();
    server.attach(pair.server);
    const client = new ApiClient<ProductivityCoreMethods, ProductivityCoreEvents>(pair.client);
    const events: Received[] = [];
    for (const name of eventNames) {
      client.on(name, (payload: unknown) => events.push({ name, payload }));
    }
    const opened = must(await client.call('repos.open', { path: stack.repo.path }));
    return {
      stack,
      server,
      client,
      repoId: opened.repoId,
      remote,
      workspaces,
      settings,
      search,
      terminal,
      pty,
      others: extra,
      scratch,
      events,
      git: async (args) => dec.decode((await stack.repo.git(args)).stdout).trim(),
      dispose: async () => {
        client.dispose();
        await server.dispose();
        await terminal.dispose();
        search.dispose();
        settings.dispose();
        profiles.dispose();
        workspaces.dispose();
        remote.dispose();
        for (const r of extra) await r.dispose();
        await rm(scratch, { recursive: true, force: true });
        await stack.dispose();
      },
    };
  } catch (e: unknown) {
    for (const r of extra) await r.dispose();
    await rm(scratch, { recursive: true, force: true });
    await stack.dispose();
    throw e;
  }
}
