/**
 * A server with the read and app-state groups over a test session (fakes) and connected
 * clients.
 */
import { AppStateService } from '@git-averse/application';
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import {
  InMemoryDocumentStore,
  RecordingLogger,
  scenarioBuilder,
  type ScenarioData,
} from '@git-averse/testing';

import { ApiClient } from '../client.js';
import type { ClientTransport } from '../envelope.js';
import { appStateMethods } from '../groups/appstate-methods.js';
import { LogEventSink } from '../groups/log-events.js';
import { readMethods, type ReadDeps } from '../groups/read-methods.js';
import { defaultApiLimits, type ApiLimits } from '../method-group.js';
import { ApiServer } from '../server.js';
import { InProcessTransport } from '../transports/in-process.js';

/** A small repository: two branches, a merge, a tag, a remote branch, a stash, dirty files. */
export function richScenario(): ScenarioData {
  return scenarioBuilder({ path: '/work/my repo' })
    .commit('a', { files: { 'README.md': 'hello\n', 'dir with space/ñ.txt': 'unicode\n' } })
    .commit('b', {
      files: { 'README.md': 'hello\nworld\n', 'bin.dat': new Uint8Array([0, 1, 2, 0, 255]) },
      author: { name: 'Bob Ünïcode', email: 'bob@example.com' },
      message: 'Second commit\n\nBody text.\n\nCo-authored-by: Carol <carol@example.com>',
    })
    .branch('feature', { checkout: true })
    .commit('c', { files: { 'src/x.ts': 'export {};\n' } })
    .checkout('main')
    .commit('d', { files: { 'README.md': 'hello\nworld\nagain\n' } })
    .merge('m', 'feature', { message: 'Merge feature' })
    .tag('v1.0.0', { at: 'b', message: 'release' })
    .remoteBranch('origin', 'main', { at: 'b' })
    .upstream('main', 'origin')
    .stash({ message: 'wip', files: { 'README.md': 'stashed\n' } })
    .worktree({ 'README.md': 'dirty\r\n', 'new file.txt': 'new\n' })
    .config('user.name', 'Zoë')
    .build();
}

export interface ReadRig {
  readonly s: TestSession;
  readonly data: ScenarioData;
  readonly server: ApiServer;
  readonly logger: RecordingLogger;
  readonly logs: LogEventSink;
  readonly appState: AppStateService;
  readonly client: ApiClient;
  connect(): ApiClient;
  /** The repository id of the session (opened on the main client). */
  repoId: string;
  dispose(): Promise<void>;
}

export interface ReadRigOptions {
  readonly data?: ScenarioData;
  readonly limits?: Partial<ApiLimits>;
  readonly deps?: Partial<ReadDeps>;
  readonly open?: boolean;
}

export async function readRig(o: ReadRigOptions = {}): Promise<ReadRig> {
  const data = o.data ?? richScenario();
  const s = await createTestSession({ readModel: data });
  const logger = new RecordingLogger();
  const logs = new LogEventSink('warn');
  const appState = new AppStateService(new InMemoryDocumentStore(), s.clock, logger);
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: s.registry,
        clock: s.clock,
        logger,
        app: { version: '0.1.0-test' },
        logs,
        ...o.deps,
      }),
      appStateMethods({ appState }),
    ],
    logger,
    clock: s.clock,
    limits: { ...defaultApiLimits, ...o.limits },
    validateResults: true,
  });
  const clients: ApiClient[] = [];
  const connect = (): ApiClient => {
    const [c, t]: [ClientTransport, ClientTransport] = InProcessTransport.pair();
    server.attach(t);
    const client = new ApiClient(c);
    clients.push(client);
    return client;
  };
  const client = connect();
  const rig: ReadRig = {
    s,
    data,
    server,
    logger,
    logs,
    appState,
    client,
    connect,
    repoId: s.id,
    dispose: async () => {
      for (const c of clients) c.dispose();
      await server.dispose();
      appState.dispose();
      await s.dispose();
    },
  };
  if (o.open !== false) {
    const opened = await client.call('repos.open', {
      path: data.repo.worktree ?? data.repo.gitDir,
    });
    if (!opened.ok) throw new Error(`repos.open failed: ${opened.error.code}`);
    rig.repoId = opened.value.repoId;
  }
  return rig;
}
