/**
 * Integration rig: the full remote stack on a real temporary repository (`openLocalStack` of
 * `@git-averse/application-testing`: real git CLI engine and command pipeline; the real remote
 * engine and askpass bridge; `createRemoteServices` with every remote handler registered) served
 * through an `ApiServer` with the read and remote groups, with a client over each transport.
 * Remotes are local bare repositories (file paths and file:// URLs) and, for credentials, a
 * local smart-HTTP server on 127.0.0.1.
 */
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
import { createRemoteServices, type RemoteServices } from '@git-averse/application';
import {
  nodeFileSystem,
  openLocalStack,
  realClock,
  realRemoteEngine,
  type LocalStack,
} from '@git-averse/application-testing';
import type { RepoFixtureBuilder } from '@git-averse/git-fixtures';

import { remoteMethods } from '../methods.js';
import type { RemoteCoreEvents, RemoteCoreMethods } from '../schemas.js';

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
export interface RemoteRig {
  readonly stack: LocalStack;
  readonly services: RemoteServices;
  readonly server: ApiServer;
  readonly client: ApiClient<RemoteCoreMethods, RemoteCoreEvents>;
  readonly repoId: string;
  /** Events the first client received, in order. */
  readonly events: { readonly name: string; readonly payload: unknown }[];
  /** `git` in the fixture environment (default cwd: the repository), trimmed stdout. */
  git(args: readonly string[], cwd?: string): Promise<string>;
  /** The bare `origin` of the fixture repository. */
  bare(): string;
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

const dec = new TextDecoder();

/** Options of {@link bootRemote}. */
export interface RemoteRigOptions {
  readonly credentialTimeoutMs?: number;
  readonly stallTimeoutMs?: number;
}

/** Boots the stack on the repository of `builder`. */
export async function bootRemote(
  builder: RepoFixtureBuilder,
  kind: TransportKind = 'in-process',
  o: RemoteRigOptions = {},
): Promise<RemoteRig> {
  const stack = await openLocalStack(builder);
  const engine = realRemoteEngine(stack.engines, {
    ...(o.stallTimeoutMs === undefined ? {} : { stallTimeoutMs: o.stallTimeoutMs }),
  });
  const services = createRemoteServices({
    executor: stack.executor,
    remote: engine.remote,
    clock: realClock,
    logger: stack.session.logger,
    fs: nodeFileSystem,
    askpass: { start: (h) => engine.startAskpass(h) },
    ...(o.credentialTimeoutMs === undefined ? {} : { credentialTimeoutMs: o.credentialTimeoutMs }),
  });
  for (const h of services.handlers) stack.registry.register(h);
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: stack.session.registry,
        clock: stack.session.clock,
        logger: stack.session.logger,
        app: { version: '0.3.0-test' },
      }),
      remoteMethods({ services, sessions: stack.session.registry, clock: realClock }),
    ],
    logger: stack.session.logger,
    clock: stack.session.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const pair = transportKinds[kind]();
  server.attach(pair.server);
  const client = new ApiClient<RemoteCoreMethods, RemoteCoreEvents>(pair.client);
  const events: RemoteRig['events'][number][] = [];
  for (const name of watched) client.on(name, (payload: unknown) => events.push({ name, payload }));
  const opened = must(await client.call('repos.open', { path: stack.repo.path }));
  return {
    stack,
    services,
    server,
    client,
    repoId: opened.repoId,
    events,
    git: async (args, cwd) => {
      const r = await stack.repo.git(args, cwd === undefined ? {} : { cwd });
      return dec.decode(r.stdout).trim();
    },
    bare: () => {
      const bare = stack.repo.remotes['origin'];
      if (bare === undefined) throw new Error('the fixture has no origin');
      return bare;
    },
    dispose: async () => {
      client.dispose();
      await server.dispose();
      services.dispose();
      await stack.dispose();
    },
  };
}
