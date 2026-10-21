/**
 * Unit-test rig: an `ApiServer` with the read group and the remote group over fake services and
 * an in-memory repository session, with clients over the in-process transport.
 */
import {
  ApiClient,
  ApiServer,
  InProcessTransport,
  defaultApiLimits,
  readMethods,
  type ApiLimits,
} from '@git-averse/api';
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { RecordingLogger, scenarioBuilder } from '@git-averse/testing';

import { remoteMethods } from '../methods.js';
import type { RemoteCoreEvents, RemoteCoreMethods } from '../schemas.js';

import { fakeRemoteServices, type FakeRemoteServices } from './fake-services.js';

/** The booted unit rig. */
export interface UnitRig extends FakeRemoteServices {
  readonly session: TestSession;
  readonly server: ApiServer;
  readonly client: ApiClient<RemoteCoreMethods, RemoteCoreEvents>;
  readonly repoId: string;
  /** Events the first client received, in order. */
  readonly events: { readonly name: string; readonly payload: unknown }[];
  /** Another connection that did not open the repository. */
  connect(): ApiClient<RemoteCoreMethods, RemoteCoreEvents>;
  dispose(): Promise<void>;
}

const watched = [
  'network.progress',
  'credential.requested',
  'credential.resolved',
  'autoFetch.started',
  'autoFetch.finished',
  'autoFetch.failed',
] as const;

/** Options of {@link bootUnit}. */
export interface UnitOptions {
  readonly limits?: Partial<ApiLimits>;
}

/** Boots the rig. */
export async function bootUnit(o: UnitOptions = {}): Promise<UnitRig> {
  const data = scenarioBuilder({ path: '/repo' })
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .build();
  const session = await createTestSession({ readModel: data });
  const fake = fakeRemoteServices(session.clock);
  const logger = new RecordingLogger();
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: session.registry,
        clock: session.clock,
        logger,
        app: { version: '0.3.0-unit' },
      }),
      remoteMethods({ services: fake.services, sessions: session.registry, clock: session.clock }),
    ],
    logger,
    clock: session.clock,
    limits: { ...defaultApiLimits, ...o.limits },
    validateResults: true,
  });
  const clients: ApiClient<RemoteCoreMethods, RemoteCoreEvents>[] = [];
  const connect = (): ApiClient<RemoteCoreMethods, RemoteCoreEvents> => {
    const [c, s] = InProcessTransport.pair();
    server.attach(s);
    const client = new ApiClient<RemoteCoreMethods, RemoteCoreEvents>(c);
    clients.push(client);
    return client;
  };
  const client = connect();
  const events: { name: string; payload: unknown }[] = [];
  for (const name of watched) client.on(name, (payload: unknown) => events.push({ name, payload }));
  const opened = await client.call('repos.open', { path: '/repo' });
  if (!opened.ok) throw new Error(`repos.open failed: ${opened.error.code}`);
  return {
    ...fake,
    session,
    server,
    client,
    repoId: opened.value.repoId,
    events,
    connect,
    dispose: async () => {
      for (const c of clients) c.dispose();
      fake.credentials.dispose();
      await server.dispose();
      await session.dispose();
    },
  };
}
