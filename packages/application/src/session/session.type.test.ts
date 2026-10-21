import { describe, expectTypeOf, it } from 'vitest';

import type { ChangeArea, Generations, RepoId, RepositoryInfo } from '@git-averse/domain';
import type { AppError, AsyncResult, EventBus, Logger } from '@git-averse/kernel';
import type { GitEngine } from '@git-averse/ports';

import * as barrel from './index.js';
import type {
  EngineFactory,
  GenerationClock,
  RefreshScheduler,
  RepoEventMap,
  RepoLock,
  RepositorySession,
  SessionCaches,
  SessionVisibility,
} from './index.js';

describe('session public types', () => {
  it('RepositorySession is not constructible outside the registry', () => {
    // Every public member is supplied, so only the module-private brand is missing.
    const fake = {
      id: '' as RepoId,
      info: {} as RepositoryInfo,
      engine: {} as GitEngine,
      lock: {} as RepoLock,
      caches: {} as SessionCaches,
      generations: {} as GenerationClock,
      refresh: {} as RefreshScheduler,
      events: {} as EventBus<RepoEventMap>,
      logger: {} as Logger,
      visibility: 'visible' as SessionVisibility,
      setVisibility: () => undefined,
      dispose: () => Promise.resolve(),
    };
    // @ts-expect-error -- the module-private brand cannot be supplied by an object literal.
    const session: RepositorySession = fake;
    expectTypeOf(session).toEqualTypeOf<RepositorySession>();
    expectTypeOf(fake).toExtend<Omit<RepositorySession, symbol>>();
    // Neither the implementation class nor the brand symbol is exported.
    expectTypeOf(barrel).not.toHaveProperty('SessionImpl');
    expectTypeOf(barrel).not.toHaveProperty('sessionBrand');
    expectTypeOf(barrel).not.toHaveProperty('SessionRepoLock');
  });

  it('exports exactly the planned runtime values', () => {
    expectTypeOf<keyof typeof barrel>().toEqualTypeOf<
      | 'GenerationClock'
      | 'SessionCaches'
      | 'liveCacheKeyPrefix'
      | 'sessionCacheAreas'
      | 'PathClassifier'
      | 'RefreshScheduler'
      | 'WatcherHub'
      | 'ResourceGovernor'
      | 'visibilityWeights'
      | 'createCompositeEngine'
      | 'CommitGraphMaintenance'
      | 'RepositoryRegistry'
    >();
  });

  it('RepoEventMap payloads match the plan', () => {
    expectTypeOf<RepoEventMap['repo.changed']>().toEqualTypeOf<{
      readonly areas: readonly ChangeArea[];
      readonly generations: Generations;
      readonly cause: 'watcher' | 'command' | 'manual';
    }>();
    expectTypeOf<RepoEventMap['repo.degraded']>().toEqualTypeOf<{ readonly reason: string }>();
    expectTypeOf<RepoEventMap['refresh.failed']>().toEqualTypeOf<{ readonly error: AppError }>();
  });

  it('RepoLock reads and writes are Result-typed and writes declare their touches', () => {
    expectTypeOf<RepoLock['write']>()
      .parameter(1)
      .toHaveProperty('touches')
      .toEqualTypeOf<readonly ChangeArea[]>();
    expectTypeOf<ReturnType<RepoLock['snapshotRead']>>().toEqualTypeOf<AsyncResult<unknown>>();
    expectTypeOf<RepoLock['state']>().toEqualTypeOf<{
      readonly readers: number;
      readonly writer: boolean;
      readonly queued: number;
    }>();
  });

  it('EngineFactory creates engines for discovered repositories', () => {
    expectTypeOf<EngineFactory['create']>().parameter(0).toHaveProperty('commonDir');
    expectTypeOf<RepositorySession['visibility']>().toEqualTypeOf<
      'visible' | 'hidden' | 'background'
    >();
  });
});
