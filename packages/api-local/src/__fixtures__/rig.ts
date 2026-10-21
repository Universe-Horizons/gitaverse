/**
 * Test rig: the full local stack of a real temporary repository (the application package's
 * integration harness: test CLI engine, command pipeline with the local and signing handlers,
 * local services) served through an `ApiServer` with the read and local groups, with clients
 * over each transport.
 *
 * The harness is a copy of the application package's own (see `cli-engine.ts`): the production
 * git CLI engine may not be imported here (package-graph.json), and the test engine already
 * implements every port the local handlers use on real git.
 */
import { mkdtemp } from 'node:fs/promises';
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
import { SigningService, signingHandlers } from '@git-averse/application';
import { nodeFileSystem } from '@git-averse/application-testing';
import type { RepoFixtureBuilder } from '@git-averse/git-fixtures';
import type { GpgPort } from '@git-averse/ports';
import { FakeEnv, RecordingLogger, scriptedPort } from '@git-averse/testing';

import { localMethods } from '../methods.js';
import type { CoreEvents, CoreMethods } from '../schemas.js';

import { openLocal, type LocalStack } from './harness.js';

/** A connected transport pair. */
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

/** The booted stack. */
export interface LocalRig {
  readonly stack: LocalStack;
  readonly server: ApiServer;
  readonly client: ApiClient<CoreMethods, CoreEvents>;
  /** The repository id the API knows (after `repos.open`). */
  readonly repoId: string;
  readonly gpg: ReturnType<typeof scriptedPort<GpgPort>>;
  /** The home directory the signing service sees (the isolated environment's temporary HOME). */
  readonly homeDir: string;
  /** Events the first client received, in order. */
  readonly events: { readonly name: keyof CoreEvents; readonly payload: unknown }[];
  dispose(): Promise<void>;
}

const watchedEvents = [
  'op.started',
  'op.output',
  'op.progress',
  'op.finished',
  'journal.changed',
] as const;

/** Unwraps a result in a test. */
export function must<T>(
  r: { ok: true; value: T } | { ok: false; error: { code: string; message: { fallback: string } } },
): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** Boots the stack on the repository of `builder`. */
export async function bootLocal(
  builder: RepoFixtureBuilder,
  kind: TransportKind = 'in-process',
): Promise<LocalRig> {
  const stack = await openLocal(builder);
  const gpg = scriptedPort<GpgPort>('gpg');
  // The signing service reads `<home>/.ssh` on the real file system: give every rig its own
  // home under the isolated environment's temporary HOME (removed with it), never a developer's.
  const homeDir = await mkdtemp(join(stack.repo.env['HOME'] ?? stack.repo.path, 'home-'));
  const signing = new SigningService({
    gpg,
    fs: nodeFileSystem,
    env: new FakeEnv({ homeDir }),
    executor: stack.executor,
  });
  for (const h of signingHandlers) stack.registry.register(h);
  const logger = new RecordingLogger();
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: stack.session.registry,
        clock: stack.session.clock,
        logger,
        app: { version: '0.2.0-test' },
      }),
      localMethods({
        executor: stack.executor,
        registry: stack.registry,
        journal: stack.journal,
        services: stack.services,
        signing,
        sessions: stack.session.registry,
      }),
    ],
    logger,
    clock: stack.session.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const pair = transportKinds[kind]();
  server.attach(pair.server);
  const client = new ApiClient<CoreMethods, CoreEvents>(pair.client);
  const events: LocalRig['events'][number][] = [];
  for (const name of watchedEvents) {
    client.on(name, (payload: unknown) => events.push({ name, payload }));
  }
  const opened = must(await client.call('repos.open', { path: stack.repo.path }));
  return {
    stack,
    server,
    client,
    repoId: opened.repoId,
    gpg,
    homeDir,
    events,
    dispose: async () => {
      client.dispose();
      await server.dispose();
      await stack.dispose();
    },
  };
}
