import { describe, expectTypeOf, it } from 'vitest';

import type { CatFileBatchPool, GitExecutor, GitInstallation } from '@git-averse/git-cli-exec';
import type { GitVersion as ParserGitVersion } from '@git-averse/git-cli-parsers';
import type { GitCapabilities, GitVersion, ReadEngine } from '@git-averse/ports';

import {
  createGitCliReadEngine,
  type GitCliReadEngine,
  type GitCliReadEngineDeps,
} from './index.js';

describe('public types', () => {
  it('the engine is a ReadEngine with dispose()', () => {
    expectTypeOf(createGitCliReadEngine).returns.toEqualTypeOf<GitCliReadEngine>();
    expectTypeOf<GitCliReadEngine>().toExtend<ReadEngine>();
    expectTypeOf<GitCliReadEngine['dispose']>().toEqualTypeOf<() => Promise<void>>();
  });

  it('the dependencies are the plan’s (a GitExecutor is accepted as the executor)', () => {
    expectTypeOf<GitCliReadEngineDeps['installation']>().toEqualTypeOf<GitInstallation>();
    expectTypeOf<GitExecutor>().toExtend<GitCliReadEngineDeps['executor']>();
    expectTypeOf<GitCliReadEngineDeps['pool']>().parameter(0).toExtend<{ readonly id: string }>();
    expectTypeOf<GitCliReadEngineDeps['pool']>().returns.toEqualTypeOf<CatFileBatchPool>();
    expectTypeOf<GitCliReadEngineDeps['capabilitiesOverride']>().toEqualTypeOf<
      Partial<GitCapabilities> | undefined
    >();
  });

  it('the parsers’ GitVersion matches the ports’ (checked where both are visible)', () => {
    expectTypeOf<ParserGitVersion>().toEqualTypeOf<GitVersion>();
  });
});
