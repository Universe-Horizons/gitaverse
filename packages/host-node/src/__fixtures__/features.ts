/**
 * Shared setup of the Round 2 e2e tests: a real core (`createCore` with real git, real files,
 * real watchers) in the isolated git environment, with the credential store replaced by an
 * in-memory one (never the user's helpers or keychain) and, for hosting, the mocked network of
 * `hosting-sim.ts`. Clients are typed with `HostMethods`/`HostEvents` and attached over either
 * transport, as the UI would.
 */
import { rm } from 'node:fs/promises';
import { MessageChannel } from 'node:worker_threads';

import { InMemorySessionStore } from '@git-averse/adapter-credentials';
import { ApiClient, InProcessTransport, MessagePortTransport } from '@git-averse/api';
import type { IsolatedGitEnv } from '@git-averse/git-fixtures';

import type { Core, CoreOptions } from '../core.js';
import type { HostEvents, HostMethods } from '../methods.js';

import { bootRealCore, type RecordingSink } from './helpers.js';

/** A client of every group. */
export type HostClient = ApiClient<HostMethods, HostEvents>;

/** The transports every flow can run through. */
export const transportKinds = ['in-process', 'message-port'] as const;
export type TransportKind = (typeof transportKinds)[number];

/** One received event. */
export interface Received {
  readonly name: string;
  readonly payload: unknown;
}

/** A booted core plus a client and the events it received. */
export interface FeatureCore {
  readonly core: Core;
  readonly client: HostClient;
  readonly events: Received[];
  readonly sink: RecordingSink;
  readonly appDataDir: string;
  readonly credentials: InMemorySessionStore;
  /** Opens `path` through the API and returns its repository id. */
  open(path: string): Promise<string>;
  dispose(): Promise<void>;
}

/** Unwraps an Ok of the API client. */
export function ok<T>(
  r: { ok: true; value: T } | { ok: false; error: { code: string; message: { fallback: string } } },
): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

/** The error code of a failed result. */
export function codeOf(r: { ok: boolean; error?: { code: string } }): string {
  if (r.ok) throw new Error('expected an error');
  return r.error?.code ?? '';
}

/** Attaches a new client to the core's server over `kind`. */
export function attachClient(
  core: Core,
  kind: TransportKind,
): { client: HostClient; close(): void } {
  if (kind === 'in-process') {
    const [client, server] = InProcessTransport.pair();
    core.server.attach(server);
    const c = new ApiClient<HostMethods, HostEvents>(client);
    return {
      client: c,
      close: () => {
        c.dispose();
      },
    };
  }
  const channel = new MessageChannel();
  core.server.attach(new MessagePortTransport(channel.port1));
  const c = new ApiClient<HostMethods, HostEvents>(new MessagePortTransport(channel.port2));
  return {
    client: c,
    close: () => {
      c.dispose();
      channel.port2.close();
    },
  };
}

/** Boots a real core with the Round 2 features and a client listening to `events`. */
export async function bootFeatureCore(
  iso: IsolatedGitEnv,
  kind: TransportKind,
  o: {
    readonly events?: readonly (keyof HostEvents)[];
    readonly extra?: Partial<CoreOptions>;
    /** Leave the app data directory in place on dispose (to start another core on it). */
    readonly keepAppData?: boolean;
  } = {},
): Promise<FeatureCore> {
  const credentials = new InMemorySessionStore();
  const extra = o.extra ?? {};
  const { core, appDataDir, sink } = await bootRealCore(iso, {
    ...extra,
    overrides: { credentialStore: credentials, ...extra.overrides },
  });
  const { client, close } = attachClient(core, kind);
  const events: Received[] = [];
  for (const name of o.events ?? []) {
    client.on(name, (payload: unknown) => {
      events.push({ name, payload });
    });
  }
  return {
    core,
    client,
    events,
    sink,
    appDataDir,
    credentials,
    open: async (path) => ok(await client.call('repos.open', { path })).repoId,
    dispose: async () => {
      close();
      await core.dispose();
      if (o.keepAppData !== true) await rm(appDataDir, { recursive: true, force: true });
    },
  };
}
