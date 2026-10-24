import { describe, expectTypeOf, it } from 'vitest';

import type { RepositoryInfo } from '@gitaverse/domain';
import type { GitRunner } from '@gitaverse/git-cli-exec';
import type { WriteEngine } from '@gitaverse/ports';

import * as barrel from './index.js';
import type { GitCliWriteEngineDeps, PoolRegistry } from './index.js';

describe('write engine public API', () => {
  it('creates exactly a WriteEngine', () => {
    expectTypeOf(barrel.createGitCliWriteEngine)
      .parameter(0)
      .toEqualTypeOf<GitCliWriteEngineDeps>();
    expectTypeOf(barrel.createGitCliWriteEngine).returns.toEqualTypeOf<WriteEngine>();
  });

  it('takes any GitRunner and a pool registry', () => {
    expectTypeOf<GitCliWriteEngineDeps['executor']>().toEqualTypeOf<GitRunner>();
    expectTypeOf<PoolRegistry['disposeFor']>().toEqualTypeOf<
      (repo: RepositoryInfo) => Promise<void>
    >();
  });

  it('exports only the factory at runtime', () => {
    expectTypeOf<keyof typeof barrel>().toEqualTypeOf<'createGitCliWriteEngine'>();
  });
});
