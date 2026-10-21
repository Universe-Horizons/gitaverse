import { describe, expect, expectTypeOf, it } from 'vitest';

import type { Oid, RepoRelativePath, RepositoryInfo } from '@git-averse/domain';
import type { CatFileBatchPool, GitRunner } from '@git-averse/git-cli-exec';
import type { AsyncResult, CallOptions } from '@git-averse/kernel';

import * as barrel from './index.js';
import type {
  ConflictEntry,
  GitCliRewriteEngineDeps,
  MergeOutcome,
  MergePreview,
  RewriteEngine,
  SequenceOutcome,
  SequencerState,
  StoppedOutcome,
} from './index.js';

describe('rewrite engine public API', () => {
  it('creates exactly a RewriteEngine from its deps', () => {
    expectTypeOf(barrel.createGitCliRewriteEngine)
      .parameter(0)
      .toEqualTypeOf<GitCliRewriteEngineDeps>();
    expectTypeOf(barrel.createGitCliRewriteEngine).returns.toEqualTypeOf<RewriteEngine>();
    expectTypeOf<GitCliRewriteEngineDeps['executor']>().toEqualTypeOf<GitRunner>();
    expectTypeOf<GitCliRewriteEngineDeps['pool']>().toEqualTypeOf<
      (repo: RepositoryInfo) => CatFileBatchPool
    >();
  });

  it('every port method takes CallOptions last and returns AsyncResult', () => {
    expectTypeOf<RewriteEngine['merge']['merge']>().returns.toEqualTypeOf<
      AsyncResult<MergeOutcome>
    >();
    expectTypeOf<RewriteEngine['merge']['preview']>().returns.toEqualTypeOf<
      AsyncResult<MergePreview>
    >();
    expectTypeOf<RewriteEngine['rebase']['start']>().returns.toEqualTypeOf<
      AsyncResult<SequenceOutcome>
    >();
    expectTypeOf<RewriteEngine['cherryPick']['pick']>().returns.toEqualTypeOf<
      AsyncResult<SequenceOutcome>
    >();
    expectTypeOf<RewriteEngine['sequencer']['state']>().returns.toEqualTypeOf<
      AsyncResult<SequencerState>
    >();
    expectTypeOf<RewriteEngine['sequencer']['abort']>().returns.toEqualTypeOf<AsyncResult<void>>();
    expectTypeOf<RewriteEngine['conflicts']['list']>().returns.toEqualTypeOf<
      AsyncResult<readonly ConflictEntry[]>
    >();
    expectTypeOf<RewriteEngine['conflicts']['takeSide']>()
      .parameter(3)
      .toEqualTypeOf<CallOptions | undefined>();
    expectTypeOf<RewriteEngine['conflicts']['markResolved']>()
      .parameter(1)
      .toEqualTypeOf<readonly RepoRelativePath[]>();
    expectTypeOf<RewriteEngine['mergeTool']['launch']>()
      .parameter(3)
      .toEqualTypeOf<CallOptions | undefined>();
  });

  it('a stopped outcome narrows by status', () => {
    const narrow = (o: SequenceOutcome): StoppedOutcome | Oid | null =>
      o.status === 'stopped' ? o : o.head;
    expectTypeOf(narrow).returns.toEqualTypeOf<StoppedOutcome | Oid | null>();
  });

  it('exports the factory, bridges and parsers at runtime', () => {
    expectTypeOf<keyof typeof barrel>().toEqualTypeOf<
      | 'createGitCliRewriteEngine'
      | 'EditorBridge'
      | 'SequenceEditorBridge'
      | 'renderRebaseTodo'
      | 'parseMergeTreeOutput'
      | 'parseUnmergedEntries'
    >();
    expect(Object.keys(barrel).sort()).toEqual([
      'EditorBridge',
      'SequenceEditorBridge',
      'createGitCliRewriteEngine',
      'parseMergeTreeOutput',
      'parseUnmergedEntries',
      'renderRebaseTodo',
    ]);
  });
});
