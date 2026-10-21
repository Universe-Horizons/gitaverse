/**
 * Integration rig: the real stack on a real temporary repository (`openLocalStack` of
 * `@git-averse/application-testing`: real git CLI engine and command pipeline; the real remote
 * engine; `createRemoteServices`; `createIntegrationServices` over an in-memory hosting world)
 * served through an `ApiServer` with the read and hosting groups, with a client over each
 * transport. The hosted URL `https://fake.example/acme/app.git` is rewritten to local bare
 * repositories with `url.<path>.insteadOf`, so nothing leaves the machine and no network is
 * touched; the OAuth loopback and the token endpoint are fakes.
 */
import { mkdir, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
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
  createIntegrationServices,
  createRemoteServices,
  remotePortRefFetcher,
  type IntegrationServices,
  type RemoteServices,
} from '@git-averse/application';
import {
  nodeFileSystem,
  openLocalStack,
  realClock,
  realRemoteEngine,
  type LocalStack,
} from '@git-averse/application-testing';
import { RepoFixture, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { FakeHttpClient, InMemoryDocumentStore } from '@git-averse/testing';

import { hostingEventNames, hostingMethods } from '../methods.js';
import type { HostingCoreEvents, HostingCoreMethods } from '../schemas.js';

import { FakeHostingWorld, fakeProviderFactory } from './fake-hosting.js';
import { FakeLoopback, MemoryCredentialStore, SequenceRandom } from './fakes.js';
import { annToken, baseId, host, oauthEndpoints, originUrl } from './unit-rig.js';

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

export const forkId = { host, owner: 'bob', name: 'app' };
export const forkUrl = `https://${host}/bob/app.git`;

/** The booted stack. */
export interface HostingRig {
  readonly stack: LocalStack;
  readonly remote: RemoteServices;
  readonly services: IntegrationServices;
  readonly world: FakeHostingWorld;
  readonly http: FakeHttpClient;
  readonly loopback: FakeLoopback;
  readonly tokens: MemoryCredentialStore;
  readonly server: ApiServer;
  readonly client: ApiClient<HostingCoreMethods, HostingCoreEvents>;
  readonly repoId: string;
  /** Commits that exist on the "hosting service". */
  readonly shas: { readonly feature: string; readonly fix: string; readonly gone: string };
  /** The bare repository behind the fork `bob/app`. */
  readonly forkPath: string;
  /** Events the client received, in order. */
  readonly events: { readonly name: string; readonly payload: unknown }[];
  /** `git` in the fixture environment (default cwd: the repository), trimmed stdout. */
  git(args: readonly string[], cwd?: string): Promise<string>;
  dispose(): Promise<void>;
}

const dec = new TextDecoder();
let forks = 0;
let clones = 0;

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

/**
 * Boots a repository whose `origin` is `https://fake.example/acme/app.git` (a local bare
 * repository), with `feature` pushed there, a fork `bob/app` (another bare repository) with
 * `fix`, and `refs/pull/3/head` on origin for a pull request whose fork was deleted. The fake
 * world serves pull requests 1 (same repository), 2 (from the fork), 3 (deleted fork), issue 42
 * and the user `ann` (token {@link annToken}); no account is connected yet.
 */
export async function bootHosting(
  env: IsolatedGitEnv,
  kind: TransportKind = 'in-process',
): Promise<HostingRig> {
  const stack = await openLocalStack(
    RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .remote('origin'),
  );
  const engine = realRemoteEngine(stack.engines);
  const remote = createRemoteServices({
    executor: stack.executor,
    remote: engine.remote,
    clock: realClock,
    logger: stack.session.logger,
    fs: nodeFileSystem,
    askpass: { start: (h) => engine.startAskpass(h) },
  });
  for (const h of remote.handlers) stack.registry.register(h);
  const git = async (args: readonly string[], cwd?: string): Promise<string> => {
    const r = await stack.repo.git(args, cwd === undefined ? {} : { cwd });
    return dec.decode(r.stdout).trim();
  };
  const originPath = stack.repo.remotes['origin'];
  if (originPath === undefined) throw new Error('the fixture has no origin');
  forks++;
  const forkPath = join(stack.repo.path, '..', `fork-bob-${String(forks)}.git`);
  await git(['clone', '-q', '--bare', originPath, forkPath]);
  await git(['config', `url.${originPath}.insteadOf`, originUrl]);
  await git(['config', `url.${forkPath}.insteadOf`, forkUrl]);
  await git(['remote', 'set-url', 'origin', originUrl]);

  const otherClone = async (bare: string) => {
    clones++;
    const dir = join(stack.repo.path, '..', `other-${String(clones)}`);
    await git(['clone', '-q', bare, dir]);
    let n = 0;
    return async (files: Readonly<Record<string, string>>, branch: string): Promise<string> => {
      n++;
      for (const [p, c] of Object.entries(files)) {
        await mkdir(dirname(join(dir, p)), { recursive: true });
        await writeFile(join(dir, p), c);
        await git(['add', '--', p], dir);
      }
      await git(['commit', '-q', '-m', `other ${String(n)}`], dir);
      await git(['push', '-q', 'origin', `HEAD:${branch}`], dir);
      const sha = await git(['rev-parse', 'HEAD'], dir);
      await git(['checkout', '-q', '--detach', 'origin/main'], dir);
      return sha;
    };
  };
  const pushOrigin = await otherClone(originPath);
  const feature = await pushOrigin({ 'feature.txt': 'f\n' }, 'refs/heads/feature');
  const gone = await pushOrigin({ 'gone.txt': 'g\n' }, 'refs/pull/3/head');
  const pushFork = await otherClone(forkPath);
  const fix = await pushFork({ 'fix.txt': 'x\n' }, 'refs/heads/fix');

  const world = new FakeHostingWorld(host);
  world.addUser('ann', annToken, 'Ann A').addUser('bob', 'fake-token-bob-0002');
  world.addRepo('acme', 'app', { httpsCloneUrl: originUrl });
  world.addRepo('bob', 'app', { fork: true, parent: baseId, httpsCloneUrl: forkUrl });
  world.addPull(baseId, {
    number: 1,
    title: 'Same repo',
    author: { login: 'ann' },
    head: { ref: 'feature', sha: feature, repo: baseId, cloneUrl: originUrl },
  });
  world.addPull(baseId, {
    number: 2,
    title: 'From fork',
    author: { login: 'bob' },
    head: { ref: 'fix', sha: fix, repo: forkId, cloneUrl: forkUrl },
  });
  world.addPull(baseId, {
    number: 3,
    title: 'Deleted fork',
    author: { login: 'carol' },
    head: { ref: 'old', sha: gone, repo: null, cloneUrl: null },
  });
  world.addIssue(baseId, { number: 42, title: 'Crash on start', labels: ['bug'] });
  world.ci.set(feature, {
    sha: feature,
    state: 'success',
    checks: [{ name: 'build', state: 'success', url: 'https://ci.example/1' }],
    url: 'https://ci.example/1',
  });

  const http = new FakeHttpClient();
  const loopback = new FakeLoopback();
  const tokens = new MemoryCredentialStore();
  const services = createIntegrationServices({
    http,
    clock: realClock,
    logger: stack.session.logger,
    store: new InMemoryDocumentStore(),
    tokens,
    random: new SequenceRandom(),
    oauthClients: (providerId) =>
      providerId === 'fake' ? { clientId: 'fake-client-id' } : undefined,
    loopback,
    remotes: remote.remotes,
    fetch: remote.fetch,
    branches: stack.services.branch,
    worktrees: stack.services.worktree,
    refFetcher: remotePortRefFetcher(engine.remote),
    providers: [fakeProviderFactory(world, { oauth: oauthEndpoints })],
  });
  const server = new ApiServer({
    groups: [
      readMethods({
        registry: stack.session.registry,
        clock: stack.session.clock,
        logger: stack.session.logger,
        app: { version: '0.5.0-test' },
      }),
      hostingMethods({ services, sessions: stack.session.registry }),
    ],
    logger: stack.session.logger,
    clock: stack.session.clock,
    limits: defaultApiLimits,
    validateResults: true,
  });
  const pair = transportKinds[kind]();
  server.attach(pair.server);
  const client = new ApiClient<HostingCoreMethods, HostingCoreEvents>(pair.client);
  const events: HostingRig['events'][number][] = [];
  for (const name of hostingEventNames) {
    client.on(name, (payload: unknown) => events.push({ name, payload }));
  }
  const opened = must(await client.call('repos.open', { path: stack.repo.path }));
  return {
    stack,
    remote,
    services,
    world,
    http,
    loopback,
    tokens,
    server,
    client,
    repoId: opened.repoId,
    shas: { feature, fix, gone },
    forkPath,
    events,
    git,
    dispose: async () => {
      client.dispose();
      await server.dispose();
      services.dispose();
      remote.dispose();
      await stack.dispose();
    },
  };
}
