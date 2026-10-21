/**
 * End-to-end support: a real fixture repository served to a real session (registry, lock,
 * caches, refresh) through the in-memory read model, re-synchronised from git after the test
 * changes the repository; an `ApiServer` with the read and app-state groups; clients over each
 * transport.
 *
 * Why not the git CLI engine: `@git-averse/api` may not import `@git-averse/git-cli-engine`,
 * not even in tests (package-graph.json). host-node (M-23) reruns these flows through
 * `createCore` with the CLI engines.
 */
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { MessageChannel } from 'node:worker_threads';

import {
  AppStateService,
  AvatarService,
  CommitGraphMaintenance,
  CommitGraphService,
  DomainGraphLayout,
  GravatarProvider,
} from '@git-averse/application';
import {
  createTestSession,
  readModelOfRepo,
  type TestSession,
} from '@git-averse/application-testing';
import { unsafeRepoRelativePath, type StatusCode, type StatusEntry } from '@git-averse/domain';
import type { Repo } from '@git-averse/git-fixtures';
import {
  FakeHttpClient,
  InMemoryDocumentStore,
  RecordingLogger,
  type InMemoryReadModel,
  type ScenarioData,
} from '@git-averse/testing';

import { ApiClient } from '../client.js';
import type { ClientTransport, ServerTransport } from '../envelope.js';
import { appStateMethods } from '../groups/appstate-methods.js';
import { readMethods } from '../groups/read-methods.js';
import { defaultApiLimits } from '../method-group.js';
import { ApiServer } from '../server.js';
import { InProcessTransport } from '../transports/in-process.js';
import { MessagePortTransport } from '../transports/message-port.js';

const modes = { head: '100644', index: '100644', worktree: '100644' } as const;

function code(c: string): StatusCode {
  // Porcelain v1 uses a space for "unmodified"; the domain uses a dot.
  return (c === ' ' ? '.' : c) as StatusCode;
}

/** Status entries, staged and worktree contents of `repo` (porcelain v1, untracked: all). */
async function workingState(repo: Repo, data: ScenarioData) {
  const out = await repo.git(['status', '--porcelain=v1', '-z', '--untracked-files=all']);
  const records = new TextDecoder().decode(out.stdout).split('\0');
  const entries: StatusEntry[] = [];
  const head = data.status.head.oid;
  const index = new Map<string, Uint8Array>();
  if (head !== undefined) {
    for (const [key, bytes] of Object.entries(data.blobs)) {
      if (key.startsWith(`${head}:`)) index.set(key.slice(head.length + 1), bytes);
    }
  }
  for (let i = 0; i < records.length; i++) {
    const rec = records[i] ?? '';
    if (rec.length < 4) continue;
    const x = rec[0] ?? ' ';
    const y = rec[1] ?? ' ';
    const path = rec.slice(3);
    let origPath: string | undefined;
    if (x === 'R' || x === 'C') origPath = records[++i];
    entries.push({
      path: unsafeRepoRelativePath(path),
      ...(origPath === undefined ? {} : { origPath: unsafeRepoRelativePath(origPath) }),
      index: x === '?' ? '?' : code(x),
      worktree: y === '?' ? '?' : code(y),
      modes,
      pathLossy: false,
    });
    if (x === 'D') index.delete(path);
    else if (x !== ' ' && x !== '?') index.set(path, (await repo.git(['show', `:${path}`])).stdout);
  }
  const worktree = new Map(index);
  for (const e of entries) {
    if (e.worktree === 'D') worktree.delete(e.path);
    else if (e.worktree !== '.') {
      worktree.set(e.path, new Uint8Array(await readFile(join(repo.path, e.path))));
    }
  }
  return { entries, index: Object.fromEntries(index), worktree: Object.fromEntries(worktree) };
}

/** The model data of `repo` now: snapshot, blobs and the working state. */
async function dataOf(repo: Repo): Promise<ScenarioData> {
  const data = (await readModelOfRepo(repo)).data;
  const { entries, index, worktree } = await workingState(repo, data);
  return {
    ...data,
    status: { ...data.status, entries, untrackedMode: 'all' },
    index,
    worktreeFiles: worktree,
  };
}

/** A connected transport pair and how to tear it down. */
export interface TransportPair {
  readonly client: ClientTransport;
  readonly server: ServerTransport;
}

/** The transports every flow runs through. */
export const transportKinds = {
  'in-process': (): TransportPair => {
    const [client, server] = InProcessTransport.pair();
    return { client, server };
  },
  'in-process (cloned)': (): TransportPair => {
    const [client, server] = InProcessTransport.pair({ clone: true });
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

export interface Core {
  readonly s: TestSession;
  readonly model: InMemoryReadModel;
  readonly server: ApiServer;
  readonly graph: CommitGraphService;
  readonly http: FakeHttpClient;
  readonly client: ApiClient;
  /** Re-reads the repository into the model (after the test changed it). */
  sync(): Promise<void>;
  connect(): ApiClient;
  dispose(): Promise<void>;
}

/** Boots a core over `repo` with clients on `kind` transports. */
export async function bootCore(
  repo: Repo,
  kind: TransportKind,
  o: { readonly gravatar?: boolean } = {},
): Promise<Core> {
  const model = await readModelOfRepo(repo);
  const first = await dataOf(repo);
  model.mutate((d) => Object.assign(d, first));
  const s = await createTestSession({ readModel: model });
  const logger = new RecordingLogger();
  const http = new FakeHttpClient();
  const store = new InMemoryDocumentStore();
  const graph = new CommitGraphService({
    layout: DomainGraphLayout.factory(s.clock),
    maintenance: new CommitGraphMaintenance(),
    clock: s.clock,
    logger,
  });
  const avatars = new AvatarService(
    [new GravatarProvider({ enabled: () => o.gravatar === true })],
    store,
    http,
    logger,
  );
  const appState = new AppStateService(store, s.clock, logger);
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: s.registry,
        clock: s.clock,
        logger,
        app: { version: '0.1.0-e2e' },
        services: { graph },
        avatars,
      }),
      appStateMethods({ appState }),
    ],
    logger,
    clock: s.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const clients: ApiClient[] = [];
  const connect = (): ApiClient => {
    const pair = transportKinds[kind]();
    server.attach(pair.server);
    const client = new ApiClient(pair.client);
    clients.push(client);
    return client;
  };
  return {
    s,
    model,
    server,
    graph,
    http,
    client: connect(),
    connect,
    sync: async () => {
      const next = await dataOf(repo);
      model.mutate((d) => Object.assign(d, next));
    },
    dispose: async () => {
      for (const c of clients) c.dispose();
      await server.dispose();
      graph.dispose();
      appState.dispose();
      await s.dispose();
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
