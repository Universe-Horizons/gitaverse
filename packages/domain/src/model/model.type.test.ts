import { describe, expectTypeOf, it } from 'vitest';

import type { Result } from '@git-averse/kernel';

import {
  parseIdentity,
  parseOid,
  parseRefName,
  parseRepoRelativePath,
  parseRevspec,
  parseTrailers,
  refKind,
  shortRef,
  type Generations,
  type Oid,
  type RefName,
  type RepoId,
  type RepoPath,
  type RepoRelativePath,
  type Revspec,
  type StatusEntry,
  type WorkingTreeStatus,
} from './index.js';

describe('model public types', () => {
  it('brands do not widen to string or to each other', () => {
    expectTypeOf<Oid>().toExtend<string>();
    expectTypeOf<string>().not.toExtend<Oid>();
    expectTypeOf<string>().not.toExtend<RefName>();
    expectTypeOf<string>().not.toExtend<RepoPath>();
    expectTypeOf<string>().not.toExtend<RepoRelativePath>();
    expectTypeOf<string>().not.toExtend<Revspec>();
    expectTypeOf<string>().not.toExtend<RepoId>();
    expectTypeOf<Oid>().not.toExtend<RefName>();
    expectTypeOf<RefName>().not.toExtend<Revspec>();
    expectTypeOf<RepoPath>().not.toExtend<RepoRelativePath>();
    expectTypeOf<RepoRelativePath>().not.toExtend<RepoPath>();
  });

  it('smart constructors return Results of the brand', () => {
    expectTypeOf(parseOid).returns.toEqualTypeOf<Result<Oid>>();
    expectTypeOf(parseRefName).returns.toEqualTypeOf<Result<RefName>>();
    expectTypeOf(parseRepoRelativePath).returns.toEqualTypeOf<Result<RepoRelativePath>>();
    expectTypeOf(parseRevspec).returns.toEqualTypeOf<Result<Revspec>>();
    expectTypeOf(parseIdentity).returns.toExtend<Result<{ name: string; email: string }>>();
  });

  it('helpers take branded inputs', () => {
    expectTypeOf(refKind).parameter(0).toEqualTypeOf<RefName>();
    expectTypeOf(shortRef).parameter(0).toEqualTypeOf<RefName>();
    expectTypeOf(parseTrailers).parameter(0).toEqualTypeOf<string>();
  });

  it('records are readonly and Generations is a closed record', () => {
    expectTypeOf<WorkingTreeStatus['entries']>().toEqualTypeOf<readonly StatusEntry[]>();
    expectTypeOf<Generations>().toHaveProperty('refs').toEqualTypeOf<number>();
    expectTypeOf<keyof Generations>().toEqualTypeOf<
      'refs' | 'head' | 'index' | 'worktree' | 'stash' | 'config' | 'opState' | 'objects'
    >();
  });
});
