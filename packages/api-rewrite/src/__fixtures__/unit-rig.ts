/**
 * Unit-test rig: an `ApiServer` with the read group and the rewrite group over fake services
 * and an in-memory repository session, with clients over the in-process transport.
 */
import {
  ApiClient,
  ApiServer,
  InProcessTransport,
  defaultApiLimits,
  readMethods,
} from '@git-averse/api';
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { RecordingLogger, scenarioBuilder } from '@git-averse/testing';

import { rewriteMethods } from '../methods.js';
import type { RewriteCoreEvents, RewriteCoreMethods } from '../schemas.js';

import { fakeRewriteServices, type FakeRewriteServices } from './fake-services.js';

/** The booted unit rig. */
export interface UnitRig extends FakeRewriteServices {
  readonly session: TestSession;
  readonly server: ApiServer;
  readonly client: ApiClient<RewriteCoreMethods, RewriteCoreEvents>;
  readonly repoId: string;
  readonly logger: RecordingLogger;
  /** Events the first client received, in order. */
  readonly events: { readonly name: string; readonly payload: unknown }[];
  /** Another connection that did not open the repository. */
  connect(): ApiClient<RewriteCoreMethods, RewriteCoreEvents>;
  dispose(): Promise<void>;
}

/** Boots the rig. */
export async function bootUnit(): Promise<UnitRig> {
  const data = scenarioBuilder({ path: '/repo' })
    .commit('a', { files: { 'a.txt': 'a\n' } })
    .build();
  const session = await createTestSession({ readModel: data });
  const fake = fakeRewriteServices();
  const logger = new RecordingLogger();
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: session.registry,
        clock: session.clock,
        logger,
        app: { version: '0.4.0-unit' },
      }),
      rewriteMethods({ services: fake.services, sessions: session.registry, logger }),
    ],
    logger,
    clock: session.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const clients: ApiClient<RewriteCoreMethods, RewriteCoreEvents>[] = [];
  const connect = (): ApiClient<RewriteCoreMethods, RewriteCoreEvents> => {
    const [c, s] = InProcessTransport.pair();
    server.attach(s);
    const client = new ApiClient<RewriteCoreMethods, RewriteCoreEvents>(c);
    clients.push(client);
    return client;
  };
  const client = connect();
  const events: { name: string; payload: unknown }[] = [];
  client.on('operation.changed', (payload: unknown) =>
    events.push({ name: 'operation.changed', payload }),
  );
  const opened = await client.call('repos.open', { path: '/repo' });
  if (!opened.ok) throw new Error(`repos.open failed: ${opened.error.code}`);
  return {
    ...fake,
    session,
    server,
    client,
    repoId: opened.value.repoId,
    logger,
    events,
    connect,
    dispose: async () => {
      for (const c of clients) c.dispose();
      await server.dispose();
      await session.dispose();
    },
  };
}
