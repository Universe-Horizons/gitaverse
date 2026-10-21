/** Type tests (T): the public API shapes of the package. */
import { describe, expectTypeOf, it } from 'vitest';

import type {
  ColumnarBatch,
  Commit,
  ConfigEntry,
  FileDiff,
  FileDiffSummary,
  FileHistoryEntry,
  Ref,
  RefName,
  RepositoryOperationState,
  StashRef,
  Submodule,
  TreeEntry,
  WorkingTreeStatus,
  Worktree,
} from '@git-averse/domain';
import type { AsyncResult, Result } from '@git-averse/kernel';

import {
  CatFileBatchParser,
  CheckRefFormatParser,
  CommitRecordParser,
  ConfigListParser,
  DiffRawParser,
  FileHistoryParser,
  ForEachRefParser,
  FormatSpec,
  GraphRecordParser,
  LsFilesParser,
  LsTreeParser,
  OperationStateReader,
  RevParseParser,
  StashListParser,
  StatusV2Parser,
  SubmoduleStatusParser,
  UnifiedDiffParser,
  Utf8StreamDecoder,
  WorktreeListParser,
  cquotePath,
  parseGitVersion,
  unquoteCPath,
  type CatFileRecord,
  type DiscoveredRepository,
  type GitVersion,
  type LsFilesEntry,
  type StreamingParser,
} from './index.js';

describe('public API types', () => {
  it('streaming parsers implement StreamingParser<T> and parseAll', () => {
    expectTypeOf(new GraphRecordParser({ oidLen: 20 })).toExtend<StreamingParser<ColumnarBatch>>();
    expectTypeOf(new CommitRecordParser({ signatures: false })).toExtend<StreamingParser<Commit>>();
    expectTypeOf(new ForEachRefParser(['refname', 'objectname'])).toExtend<StreamingParser<Ref>>();
    expectTypeOf(new UnifiedDiffParser()).toExtend<StreamingParser<FileDiff>>();
    expectTypeOf(new StashListParser()).toExtend<StreamingParser<StashRef>>();
    expectTypeOf(new FileHistoryParser()).toExtend<StreamingParser<FileHistoryEntry>>();
    expectTypeOf(new LsTreeParser()).toExtend<StreamingParser<TreeEntry>>();
    expectTypeOf(new LsFilesParser()).toExtend<StreamingParser<LsFilesEntry>>();
    expectTypeOf(new CatFileBatchParser()).toExtend<StreamingParser<CatFileRecord>>();
    expectTypeOf(new GraphRecordParser({ oidLen: 32 }).parseAll).returns.toEqualTypeOf<
      Result<ColumnarBatch[]>
    >();
    expectTypeOf<StreamingParser<number>['push']>().returns.toEqualTypeOf<readonly number[]>();
    expectTypeOf<StreamingParser<number>['end']>().returns.toEqualTypeOf<
      Result<readonly number[]>
    >();
  });

  it('GraphRecordParser accepts only the two OID lengths', () => {
    expectTypeOf<ConstructorParameters<typeof GraphRecordParser>[0]['oidLen']>().toEqualTypeOf<
      20 | 32
    >();
  });

  it('whole-output parsers return Results of domain records', () => {
    expectTypeOf(new StatusV2Parser().parseAll).returns.toEqualTypeOf<
      Result<Omit<WorkingTreeStatus, 'operation'>>
    >();
    expectTypeOf(new DiffRawParser().parseAll).returns.toEqualTypeOf<
      Result<readonly FileDiffSummary[]>
    >();
    expectTypeOf(new ConfigListParser().parseAll).returns.toEqualTypeOf<
      Result<readonly ConfigEntry[]>
    >();
    expectTypeOf(new WorktreeListParser().parseAll).returns.toEqualTypeOf<
      Result<readonly Worktree[]>
    >();
    expectTypeOf(new SubmoduleStatusParser().parseAll).returns.toEqualTypeOf<
      Result<readonly Submodule[]>
    >();
    expectTypeOf(new RevParseParser().parseAll).returns.toEqualTypeOf<
      Result<DiscoveredRepository>
    >();
    expectTypeOf(new CheckRefFormatParser().parseAll).returns.toEqualTypeOf<Result<RefName>>();
    expectTypeOf(new OperationStateReader({} as never).read).returns.toEqualTypeOf<
      AsyncResult<RepositoryOperationState>
    >();
  });

  it('FormatSpec and the text helpers have the planned shapes', () => {
    expectTypeOf(FormatSpec.RS).toEqualTypeOf<0x1e>();
    expectTypeOf(FormatSpec.stashList()).toEqualTypeOf<{
      readonly format: string;
      readonly fields: number;
    }>();
    expectTypeOf(unquoteCPath).returns.toEqualTypeOf<{ path: string; lossy: boolean }>();
    expectTypeOf(cquotePath).returns.toEqualTypeOf<string>();
    expectTypeOf(parseGitVersion).returns.toEqualTypeOf<Result<GitVersion>>();
    expectTypeOf(new Utf8StreamDecoder().decode).parameters.toEqualTypeOf<
      [Uint8Array, (boolean | undefined)?]
    >();
  });
});
