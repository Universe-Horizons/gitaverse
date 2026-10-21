/**
 * Integration stack of the workspaces module: several real fixture repositories (each with a
 * local bare `origin`), the production `RepositoryRegistry` over the real git engine, the real
 * remote services and the workspace services on the real file system.
 */
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

import {
  nodeFileSystem,
  realClock,
  realGitEngineFactory,
  realRemoteEngine,
  type RealGitEngineFactory,
} from '@git-averse/application-testing';
import { RepoFixture, type IsolatedGitEnv, type Repo } from '@git-averse/git-fixtures';
import { noopMetrics } from '@git-averse/kernel';
import { FakeFileWatcher, InMemoryDocumentStore, RecordingLogger } from '@git-averse/testing';

import {
  CommandExecutor,
  CommandRegistry,
  SnapshotStore,
  UndoBackupStrategy,
  UndoJournal,
} from '../../commands/index.js';
import { localHandlers } from '../../local/index.js';
import { createRemoteServices, type RemoteServices } from '../../remote/index.js';
import { RepositoryRegistry, ResourceGovernor } from '../../session/index.js';
import { createWorkspaceServices, type WorkspaceServices } from '../workspace-services.js';

export interface WorkspaceStack {
  readonly repos: readonly Repo[];
  readonly engines: RealGitEngineFactory;
  readonly registry: RepositoryRegistry;
  readonly remote: RemoteServices;
  readonly services: WorkspaceServices;
  readonly store: InMemoryDocumentStore;
  /** A scratch directory outside the repositories. */
  readonly scratch: string;
  git(repo: Repo, args: readonly string[], cwd?: string): Promise<string>;
  /** Commits `files` in a fresh clone of the repository's origin and pushes `main`. */
  pushFromElsewhere(repo: Repo, files: Record<string, string>): Promise<string>;
  dispose(): Promise<void>;
}

const dec = new TextDecoder();
let clones = 0;

/** `count` repositories (`one`, `two`, ...) with one commit each, pushed to their own origin. */
export async function openWorkspaceStack(
  env: IsolatedGitEnv,
  count: number,
): Promise<WorkspaceStack> {
  const names = ['one', 'two', 'three', 'four', 'five', 'six'].slice(0, count);
  const repos: Repo[] = [];
  for (const n of names) {
    repos.push(
      await RepoFixture.in(env)
        .commit(n, { files: { [`${n}.txt`]: `${n}\n` } })
        .remote('origin')
        .build(),
    );
  }
  const first = repos[0];
  if (first === undefined) throw new Error('openWorkspaceStack: need at least one repository');
  const engines = await realGitEngineFactory(first);
  const logger = new RecordingLogger();
  const store = new InMemoryDocumentStore();
  const governor = new ResourceGovernor(
    { totalBytes: 64 * 1024 * 1024, maxCatFileProcesses: 4, backgroundAfterMs: 60_000 },
    realClock,
  );
  const registry = new RepositoryRegistry({
    engineFactory: engines,
    watcher: new FakeFileWatcher(),
    fs: nodeFileSystem,
    clock: realClock,
    logger,
    metrics: noopMetrics,
    governor,
    refresh: { minWaitMs: 150, maxWaitMs: 2000, idleRefreshIndexMs: 0 },
  });
  const engine = realRemoteEngine(engines);
  const commands = new CommandRegistry();
  for (const h of localHandlers({ fs: nodeFileSystem })) commands.register(h);
  const executor = new CommandExecutor({
    registry: commands,
    journal: new UndoJournal(store, realClock, nodeFileSystem, { logger }),
    snapshots: new SnapshotStore(realClock, { backup: new UndoBackupStrategy(nodeFileSystem) }),
    clock: realClock,
    logger,
    metrics: noopMetrics,
    fs: nodeFileSystem,
  });
  const remote = createRemoteServices({
    executor,
    remote: engine.remote,
    clock: realClock,
    logger,
    fs: nodeFileSystem,
    askpass: { start: (h) => engine.startAskpass(h) },
  });
  for (const h of remote.handlers) commands.register(h);
  const services = createWorkspaceServices({
    store: new InMemoryDocumentStore(),
    clock: realClock,
    logger,
    fs: nodeFileSystem,
    sessions: registry,
    fetch: remote.fetch,
    pull: remote.pull,
    pullRequests: {
      list: () => Promise.resolve({ ok: true, value: { items: [], nextCursor: null } }),
    },
    issues: { list: () => Promise.resolve({ ok: true, value: { items: [], nextCursor: null } }) },
  });
  await services.load();
  const scratch = await mkdtemp(join(tmpdir(), 'ga-ws-'));

  const git = async (repo: Repo, args: readonly string[], cwd?: string): Promise<string> => {
    const r = await repo.git(args, cwd === undefined ? {} : { cwd });
    return dec.decode(r.stdout).trim();
  };
  return {
    repos,
    engines,
    registry,
    remote,
    services,
    store,
    scratch,
    git,
    async pushFromElsewhere(repo, files) {
      const bare = repo.remotes['origin'];
      if (bare === undefined) throw new Error('no origin');
      clones++;
      const dir = join(scratch, `elsewhere-${String(clones)}`);
      await git(repo, ['clone', '-q', bare, dir]);
      for (const [p, c] of Object.entries(files)) {
        await mkdir(dirname(join(dir, p)), { recursive: true });
        await writeFile(join(dir, p), c);
        await git(repo, ['add', '--', p], dir);
      }
      await git(repo, ['commit', '-q', '-m', 'elsewhere'], dir);
      await git(repo, ['push', '-q', 'origin', 'HEAD:main'], dir);
      return git(repo, ['rev-parse', 'HEAD'], dir);
    },
    async dispose() {
      services.dispose();
      await registry.dispose();
      await engines.dispose();
      for (const r of repos) await r.dispose();
      await rm(scratch, { recursive: true, force: true });
    },
  };
}
