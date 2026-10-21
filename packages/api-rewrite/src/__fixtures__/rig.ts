/**
 * Integration rig: the full rewrite stack on a real temporary repository (`openLocalStack` of
 * `@git-averse/application-testing`: real git CLI engine and command pipeline) plus the real
 * M-29 rewrite engine, the rewrite handlers and services, served through an `ApiServer` with the
 * read and rewrite groups, with a client over each transport.
 * The engine comes from `realRewriteEngine` of `@git-averse/application-testing` (`api-rewrite`
 * may not import `@git-averse/git-cli-engine` itself), with a process spawner for merge tools.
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
import {
  createRewriteHandlers,
  createRewriteServices,
  type RewritePorts,
  type RewriteServices,
} from '@git-averse/application';
import {
  nodeFileSystem,
  openLocalStack,
  realRewriteEngine,
  type LocalStack,
} from '@git-averse/application-testing';
import type { RepoFixtureBuilder } from '@git-averse/git-fixtures';

import { rewriteMethods } from '../methods.js';
import type { RewriteCoreEvents, RewriteCoreMethods } from '../schemas.js';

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

type RewriteEngine = RewritePorts & { dispose(): Promise<void> };

/** The real M-29 engine over the stack's installation, executor and Node adapters. */
function rewriteEngineFor(engines: LocalStack['engines']): Promise<RewriteEngine> {
  // The process spawner lets the engine start external merge tools (adapter-node's).
  return Promise.resolve(realRewriteEngine(engines, { spawner: true }));
}

/** The booted stack. */
export interface RewriteRig {
  readonly stack: LocalStack;
  readonly rewrite: RewriteEngine;
  readonly services: RewriteServices;
  readonly server: ApiServer;
  readonly client: ApiClient<RewriteCoreMethods, RewriteCoreEvents>;
  readonly repoId: string;
  /** `operation.changed` events the first client received, in order. */
  readonly events: { readonly name: string; readonly payload: unknown }[];
  /** `git` in the fixture repository, trimmed stdout. */
  git(args: readonly string[]): Promise<string>;
  /** Commit id of a revision. */
  oid(rev: string): Promise<string>;
  dispose(): Promise<void>;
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

const dec = new TextDecoder();

/** Boots the stack on the repository of `builder`. */
export async function bootRewrite(
  builder: RepoFixtureBuilder,
  kind: TransportKind = 'in-process',
): Promise<RewriteRig> {
  const stack = await openLocalStack(builder);
  let rewrite: RewriteEngine;
  try {
    rewrite = await rewriteEngineFor(stack.engines);
  } catch (e: unknown) {
    await stack.dispose();
    throw e;
  }
  for (const h of createRewriteHandlers({ ports: rewrite, fs: nodeFileSystem })) {
    stack.registry.register(h);
  }
  const services = createRewriteServices({
    executor: stack.executor,
    journal: stack.journal,
    ports: rewrite,
    fs: nodeFileSystem,
  });
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: stack.session.registry,
        clock: stack.session.clock,
        logger: stack.session.logger,
        app: { version: '0.4.0-test' },
      }),
      rewriteMethods({
        services,
        sessions: stack.session.registry,
        logger: stack.session.logger,
      }),
    ],
    logger: stack.session.logger,
    clock: stack.session.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const pair = transportKinds[kind]();
  server.attach(pair.server);
  const client = new ApiClient<RewriteCoreMethods, RewriteCoreEvents>(pair.client);
  const events: RewriteRig['events'][number][] = [];
  client.on('operation.changed', (payload: unknown) =>
    events.push({ name: 'operation.changed', payload }),
  );
  const opened = must(await client.call('repos.open', { path: stack.repo.path }));
  const git = async (args: readonly string[]): Promise<string> =>
    dec.decode((await stack.repo.git(args)).stdout).trim();
  return {
    stack,
    rewrite,
    services,
    server,
    client,
    repoId: opened.repoId,
    events,
    git,
    oid: (rev) => git(['rev-parse', '--verify', `${rev}^{commit}`]),
    dispose: async () => {
      client.dispose();
      await server.dispose();
      await rewrite.dispose();
      await stack.dispose();
    },
  };
}
