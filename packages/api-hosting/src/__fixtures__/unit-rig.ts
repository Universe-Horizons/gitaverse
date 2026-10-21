/**
 * Unit-test rig: an `ApiServer` with the read group and the hosting group over the real
 * integration services (`createIntegrationServices`) on a fake hosting world, an in-memory
 * repository session, fake remote/branch/worktree facades and clients over the in-process
 * transport. Nothing touches git, the file system or the network.
 */
import {
  ApiClient,
  ApiServer,
  InProcessTransport,
  defaultApiLimits,
  readMethods,
  type ApiLimits,
} from '@git-averse/api';
import {
  createIntegrationServices,
  type CommandResult,
  type IntegrationServices,
  type OAuthEndpoints,
  type Remote,
} from '@git-averse/application';
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { ok, secret, type Secret } from '@git-averse/kernel';
import {
  FakeHttpClient,
  InMemoryDocumentStore,
  RecordingLogger,
  scenarioBuilder,
} from '@git-averse/testing';

import { hostingMethods, hostingEventNames, type HostingApiServices } from '../methods.js';
import type { HostingCoreEvents, HostingCoreMethods } from '../schemas.js';

import { FakeHostingWorld, fakeProviderFactory } from './fake-hosting.js';
import { FakeLoopback, MemoryCredentialStore, SequenceRandom } from './fakes.js';

/** Obviously fake tokens. */
export const annToken: Secret = secret('fake-token-ann-0001');
export const bobToken: Secret = secret('fake-token-bob-0002');

export const host = 'fake.example';
export const baseId = { host, owner: 'acme', name: 'app' };
export const originUrl = `https://${host}/acme/app.git`;

/** The OAuth endpoints of the fake provider. */
export const oauthEndpoints: OAuthEndpoints = {
  authorizeUrl: `https://${host}/login/oauth/authorize`,
  tokenUrl: `https://${host}/login/oauth/access_token`,
  deviceAuthorizationUrl: `https://${host}/login/device/code`,
  scopes: ['repo', 'read:user'],
};

/** One call a fake facade received. */
export interface FacadeCall {
  readonly method: string;
  readonly args: readonly unknown[];
}

/** Options of {@link bootUnit}. */
export interface UnitOptions {
  readonly limits?: Partial<ApiLimits>;
  /** Connect the account of `ann` before the test (default true). */
  readonly account?: boolean;
  /** The URL of the repository's `origin` remote (default the fake host's `acme/app`). */
  readonly remoteUrl?: string | null;
  /** Replaces members of the services the group sees (scripted fakes). */
  readonly override?: (real: IntegrationServices) => Partial<HostingApiServices>;
}

/** The booted unit rig. */
export interface UnitRig {
  readonly world: FakeHostingWorld;
  readonly http: FakeHttpClient;
  readonly tokens: MemoryCredentialStore;
  readonly loopback: FakeLoopback;
  readonly session: TestSession;
  readonly services: IntegrationServices;
  readonly server: ApiServer;
  readonly client: ApiClient<HostingCoreMethods, HostingCoreEvents>;
  readonly logger: RecordingLogger;
  readonly repoId: string;
  /** The remotes the fake remote facade lists (mutable). */
  readonly remotes: Remote[];
  /** Calls of the fake remote, fetch, branch and worktree facades. */
  readonly facadeCalls: FacadeCall[];
  /** Events the first client received, in order. */
  readonly events: { readonly name: string; readonly payload: unknown }[];
  /** Another connection that did not open the repository. */
  connect(): ApiClient<HostingCoreMethods, HostingCoreEvents>;
  dispose(): Promise<void>;
}

const commandResult = <V>(value: V, n: number): CommandResult<V> => ({
  opId: `fake-op-${String(n)}`,
  value,
  warnings: [],
  journalEntryId: `fake-journal-${String(n)}`,
});

/** Boots the rig. */
export async function bootUnit(o: UnitOptions = {}): Promise<UnitRig> {
  const world = new FakeHostingWorld(host);
  world.addUser('ann', annToken, 'Ann A').addUser('bob', bobToken);
  world.addRepo('acme', 'app', { description: 'The app' });
  const factory = fakeProviderFactory(world, { oauth: oauthEndpoints });
  const http = new FakeHttpClient();
  const tokens = new MemoryCredentialStore();
  const loopback = new FakeLoopback();
  const logger = new RecordingLogger();
  const data = scenarioBuilder({ path: '/repo' })
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .build();
  const session = await createTestSession({ readModel: data });
  const remoteUrl = o.remoteUrl === undefined ? originUrl : o.remoteUrl;
  const remotes: Remote[] =
    remoteUrl === null
      ? []
      : [
          {
            name: 'origin',
            fetchUrl: remoteUrl,
            pushUrls: [remoteUrl],
            fetchRefspecs: ['+refs/heads/*:refs/remotes/origin/*'],
            credentialsInUrl: false,
          },
        ];
  const facadeCalls: FacadeCall[] = [];
  let n = 0;
  type Deps = Parameters<typeof createIntegrationServices>[0];
  /** The fake facades return minimal values; the services only read what these provide. */
  const facade = <K extends keyof Deps>(_name: K, v: unknown): Deps[K] => v as Deps[K];
  const services = createIntegrationServices({
    http,
    clock: session.clock,
    logger,
    store: new InMemoryDocumentStore(),
    tokens,
    random: new SequenceRandom(),
    oauthClients: (providerId) =>
      providerId === 'fake' ? { clientId: 'fake-client-id' } : undefined,
    loopback,
    remotes: facade('remotes', {
      list: () => Promise.resolve(ok([...remotes])),
      add: (_s: unknown, req: { name: string; url: string }) => {
        facadeCalls.push({ method: 'remotes.add', args: [req] });
        const r: Remote = {
          name: req.name,
          fetchUrl: req.url,
          pushUrls: [req.url],
          fetchRefspecs: [],
          credentialsInUrl: false,
        };
        remotes.push(r);
        return Promise.resolve(ok(commandResult(r, ++n)));
      },
      remove: (_s: unknown, name: string) => {
        facadeCalls.push({ method: 'remotes.remove', args: [name] });
        const i = remotes.findIndex((r) => r.name === name);
        if (i >= 0) remotes.splice(i, 1);
        return Promise.resolve(ok(commandResult(undefined, ++n)));
      },
    }),
    fetch: facade('fetch', {
      fetch: (_s: unknown, req: { remotes: readonly string[] }) => {
        facadeCalls.push({ method: 'fetch.fetch', args: [req] });
        return Promise.resolve(ok({ remotes: [...req.remotes], updates: [], warnings: [] }));
      },
    }),
    branches: facade('branches', {
      create: (_s: unknown, name: string, opts: unknown) => {
        facadeCalls.push({ method: 'branches.create', args: [name, opts] });
        return Promise.resolve(ok(commandResult({ name }, ++n)));
      },
      checkout: (_s: unknown, target: string, opts: unknown) => {
        facadeCalls.push({ method: 'branches.checkout', args: [target, opts] });
        return Promise.resolve(ok(commandResult({ target }, ++n)));
      },
      setUpstream: (_s: unknown, branch: string, upstream: string | null) => {
        facadeCalls.push({ method: 'branches.setUpstream', args: [branch, upstream] });
        return Promise.resolve(ok(commandResult(undefined, ++n)));
      },
    }),
    worktrees: facade('worktrees', {
      add: (_s: unknown, opts: { path: string }) => {
        facadeCalls.push({ method: 'worktrees.add', args: [opts] });
        return Promise.resolve(ok(commandResult({ path: opts.path }, ++n)));
      },
    }),
    providers: [factory],
  });
  if (o.account !== false) {
    const connected = await services.accounts.connect({ providerId: 'fake', token: annToken });
    if (!connected.ok) throw new Error(`rig: connect failed: ${connected.error.code}`);
  }
  // Setup calls (the account's sign-in) are not part of any test's expectations.
  world.calls.length = 0;
  const seen: HostingApiServices = { ...services, ...(o.override?.(services) ?? {}) };
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: session.registry,
        clock: session.clock,
        logger,
        app: { version: '0.5.0-unit' },
      }),
      hostingMethods({ services: seen, sessions: session.registry }),
    ],
    logger,
    clock: session.clock,
    limits: { ...defaultApiLimits, ...o.limits },
    validateResults: true,
  });
  const clients: ApiClient<HostingCoreMethods, HostingCoreEvents>[] = [];
  const connect = (): ApiClient<HostingCoreMethods, HostingCoreEvents> => {
    const [c, s] = InProcessTransport.pair();
    server.attach(s);
    const client = new ApiClient<HostingCoreMethods, HostingCoreEvents>(c);
    clients.push(client);
    return client;
  };
  const client = connect();
  const events: { name: string; payload: unknown }[] = [];
  for (const name of hostingEventNames) {
    client.on(name, (payload: unknown) => events.push({ name, payload }));
  }
  const opened = await client.call('repos.open', { path: '/repo' });
  if (!opened.ok) throw new Error(`repos.open failed: ${opened.error.code}`);
  return {
    world,
    http,
    tokens,
    loopback,
    session,
    services,
    server,
    client,
    logger,
    repoId: opened.value.repoId,
    remotes,
    facadeCalls,
    events,
    connect,
    dispose: async () => {
      for (const c of clients) c.dispose();
      await server.dispose();
      services.dispose();
      await session.dispose();
    },
  };
}
