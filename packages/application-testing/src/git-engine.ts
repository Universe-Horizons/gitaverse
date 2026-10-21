/**
 * The real git engine for integration tests: the production read (M-13) and write (M-14) git CLI
 * engines over the production executor (M-12) and Node adapters (M-10), composed like
 * `host-node`'s `createCore`, but running git in a fixture's isolated environment (temporary HOME,
 * pinned global config, no system config, no credential helper or agent of the developer).
 *
 * This is the one shared git engine of the application-level tests (Round 1 open issue #3): the
 * test-only CLI engines that `application` and `api-local` kept under `__fixtures__` are gone.
 * `application-testing` may import `git-cli-exec`, `git-cli-engine` and `adapter-node` for this
 * purpose only (package-graph.json; testing.md §"Shared real engine").
 */
import { isAbsolute } from 'node:path';

import { NodeEnv, NodeFileSystem, NodeProcessSpawner, SystemClock } from '@git-averse/adapter-node';
import { createCompositeEngine, type EngineFactory } from '@git-averse/application';
import type { RepositoryInfo } from '@git-averse/domain';
import {
  createGitCliReadEngine,
  createGitCliWriteEngine,
  type GitCliReadEngine,
} from '@git-averse/git-cli-engine';
import {
  CatFileBatchPool,
  GitExecutor,
  GitLocator,
  ProcessScheduler,
  StderrClassifier,
  type GitInstallation,
} from '@git-averse/git-cli-exec';
import { noopMetrics, ok } from '@git-averse/kernel';
import type { ClockPort, FileSystemPort, GitEngine } from '@git-averse/ports';
import { RecordingLogger } from '@git-averse/testing';

/** Where the engine's git runs: a fixture repository or isolated environment. */
export interface GitEnvSource {
  /** The complete child environment (the fixture's isolated one). */
  readonly env: Readonly<Record<string, string>>;
  /** The git executable (absolute, or a name resolved on `env.PATH`). */
  readonly gitExecutable: string;
}

/** Options of {@link realGitEngineFactory}. */
export interface RealGitEngineOptions {
  /** Logger of the stack (default: a fresh `RecordingLogger`). */
  readonly logger?: RecordingLogger;
}

/**
 * An `EngineFactory` (for `RepositoryRegistry` / `createTestSession({ engineFactory })`) over the
 * real git CLI engine, plus what tests need besides.
 */
export interface RealGitEngineFactory extends EngineFactory {
  readonly installation: GitInstallation;
  readonly executor: GitExecutor;
  readonly fs: FileSystemPort;
  readonly clock: ClockPort;
  readonly logger: RecordingLogger;
  /** A standalone engine (all read and write ports); the caller disposes it. */
  engine(): GitEngine;
  /** Disposes the shared discovery engine and every engine still open. */
  dispose(): Promise<void>;
}

const installations = new Map<string, Promise<GitInstallation>>();

function locate(source: GitEnvSource, deps: { fs: FileSystemPort; logger: RecordingLogger }) {
  const key = `${source.gitExecutable}\0${source.env['PATH'] ?? ''}`;
  let located = installations.get(key);
  if (located === undefined) {
    const env = new NodeEnv('git-averse-test', {
      platform: process.platform,
      env: source.env,
      homedir: source.env['HOME'] ?? '',
      tmpdir: source.env['TMPDIR'] ?? '',
      cpuCount: 4,
    });
    located = new GitLocator({
      env,
      fs: deps.fs,
      logger: deps.logger,
      spawner: new NodeProcessSpawner(),
    })
      .locate(isAbsolute(source.gitExecutable) ? source.gitExecutable : undefined)
      .then((r) => {
        if (!r.ok) throw new Error(`realGitEngine: ${r.error.code} ${r.error.message.fallback}`);
        return r.value;
      });
    installations.set(key, located);
    located.catch(() => installations.delete(key));
  }
  return located;
}

/**
 * Builds the real engine stack for git in `source`'s isolated environment. The installation is
 * located once per executable; its environment is always `source.env`, so git never sees the
 * developer's configuration.
 */
export async function realGitEngineFactory(
  source: GitEnvSource,
  o: RealGitEngineOptions = {},
): Promise<RealGitEngineFactory> {
  const logger = o.logger ?? new RecordingLogger();
  const fs = new NodeFileSystem();
  const clock = new SystemClock();
  const base = await locate(source, { fs, logger });
  const installation: GitInstallation = { ...base, env: source.env };
  const scheduler = new ProcessScheduler({
    maxConcurrent: 6,
    reservedInteractive: 1,
    perRepoMax: 6,
    clock,
    metrics: noopMetrics,
  });
  const executor = new GitExecutor({
    spawner: new NodeProcessSpawner(),
    scheduler,
    clock,
    logger,
    metrics: noopMetrics,
    classifier: new StderrClassifier(),
    indexLockRetryDelayMs: 20,
  });
  const readEngine = (): GitCliReadEngine =>
    createGitCliReadEngine({
      installation,
      executor,
      fs,
      clock,
      logger,
      pool: (repo: RepositoryInfo) =>
        new CatFileBatchPool(executor, repo, {
          max: 2,
          idleMs: 10_000,
          inlineMaxBytes: 1024 * 1024,
          installation,
          clock,
        }),
    });
  const open = new Set<GitEngine>();
  const engine = (): GitEngine => {
    const read = readEngine();
    const write = createGitCliWriteEngine({
      installation,
      executor,
      fs,
      clock,
      logger,
      pools: { disposeFor: () => read.dispose() },
    });
    const composite = createCompositeEngine([read, write], read.capabilities);
    const made: GitEngine = {
      ...composite,
      dispose: async () => {
        open.delete(made);
        await composite.dispose();
      },
    };
    open.add(made);
    return made;
  };
  const shared = readEngine();
  return {
    installation,
    executor,
    fs,
    clock,
    logger,
    discover: (path, opts) => shared.discovery.discover(path, opts),
    create: () => Promise.resolve(ok(engine())),
    engine,
    async dispose() {
      for (const e of [...open]) await e.dispose();
      await shared.dispose();
    },
  };
}
