/**
 * Type-level tests of the port contracts (T layer): checked by `tsc` (`npm run typecheck`);
 * the `expectTypeOf` calls are no-ops at runtime.
 */
import { describe, expectTypeOf, it } from 'vitest';

import type {
  AuthorTable,
  Blob,
  ColumnarBatch as DomainColumnarBatch,
  Commit,
  CommitGraphStore,
  CommitSummary,
  Diff,
  FileDiff,
  FileHistoryEntry,
  GraphQuery as DomainGraphQuery,
  GraphStoreView as DomainGraphStoreView,
  HeadState,
  LaneLayoutOptions as DomainLaneLayoutOptions,
  LaneRows as DomainLaneRows,
  Oid,
  Ref,
  RefName,
  RepoPath,
  RepositoryInfo,
  StashRef,
  WorkingTreeStatus,
} from '@git-averse/domain';
import type {
  AsyncResult,
  CallOptions,
  Release,
  Result,
  ResultStream,
  TimerSource,
} from '@git-averse/kernel';
import { assertNever } from '@git-averse/kernel';

import {
  engineHas,
  type AuthorLookup,
  type BlobPort,
  type BranchDeleteOptions,
  type BranchPort,
  type BranchRenameOptions,
  type ChildProcessHandle,
  type ClockPort,
  type ColumnarBatch,
  type CommitLogPort,
  type CommitPort,
  type ConfigPort,
  type DiffPort,
  type DiffSpec,
  type DiffSpecKind,
  type DocumentStorePort,
  type EnvPort,
  type FileHistoryPort,
  type FileSystemPort,
  type FileWatcherPort,
  type GitCapabilities,
  type GitEngine,
  type GpgPort,
  type GraphLayoutPort,
  type GraphQuery,
  type GraphSourcePort,
  type GraphStoreView,
  type HooksPort,
  type HttpClientPort,
  type LaneLayoutOptions,
  type LaneRows,
  type MaintenancePort,
  type Pathspec,
  type ProcessSpawnerPort,
  type ReadEngine,
  type RefUpdatePort,
  type RefsPort,
  type RepositoryDiscoveryPort,
  type ResetPort,
  type RevertPort,
  type StashPort,
  type StatusPort,
  type SubmodulePort,
  type TagPort,
  type UpdatableRef,
  type UpstreamOptions,
  type VersionedDocument,
  type WorkingTreePort,
  type WorktreeAddOptions,
  type WorktreePort,
  type WriteEngine,
} from './index.js';

// ---------------------------------------------------------------------------------------------
// Checkers: each yields the names of the members that break a rule (`never` when all comply).
// ---------------------------------------------------------------------------------------------

type Fn = (...args: never[]) => unknown;

type DropLast<T extends readonly unknown[]> = T extends readonly [...infer Init, unknown]
  ? Init
  : never;
type Last<T extends readonly unknown[]> = T extends readonly [...unknown[], infer L] ? L : never;

/** `CallOptions` is the type of the last parameter, and that parameter is optional. */
type TakesCallOptionsLast<F extends Fn> =
  Required<Parameters<F>> extends infer P extends readonly unknown[]
    ? [Exclude<Last<P>, undefined>] extends [CallOptions]
      ? [CallOptions] extends [Exclude<Last<P>, undefined>]
        ? DropLast<P> extends Parameters<F>
          ? true
          : false
        : false
      : false
    : false;

/** Async results only: `AsyncResult<T>` or `ResultStream<T>`, never a bare promise or value. */
type ReturnsResult<F extends Fn> =
  ReturnType<F> extends AsyncResult<unknown> | ResultStream<unknown> ? true : false;

/** Members of `P` that are methods but break the async-port rules. */
type AsyncViolations<P> = {
  [K in keyof P]-?: P[K] extends Fn
    ? [TakesCallOptionsLast<P[K]>, ReturnsResult<P[K]>] extends [true, true]
      ? never
      : K
    : never;
}[keyof P];

/** Ports of an engine projection, by member name, with their violations. */
type EngineViolations<E> = {
  [K in keyof E]-?: K extends 'capabilities' ? never : AsyncViolations<NonNullable<E[K]>>;
}[keyof E];

type RequiredKeys<T> = {
  [K in keyof T]-?: Record<string, never> extends Pick<T, K> ? never : K;
}[keyof T];
type OptionalKeys<T> = Exclude<keyof T, RequiredKeys<T>>;

type ReadEngineKey =
  | 'discovery'
  | 'graph'
  | 'log'
  | 'refs'
  | 'status'
  | 'diff'
  | 'blob'
  | 'history'
  | 'config'
  | 'capabilities';
type WriteEngineKey =
  | 'workingTree'
  | 'commit'
  | 'branch'
  | 'tag'
  | 'stash'
  | 'reset'
  | 'revert'
  | 'refUpdate'
  | 'worktree'
  | 'submodule'
  | 'hooks'
  | 'maintenance';

describe('checkers (self-test)', () => {
  interface GoodPort {
    a(x: string, o?: CallOptions): AsyncResult<number>;
    b(o?: CallOptions): ResultStream<string>;
    c(x: string, y?: number, o?: CallOptions): AsyncResult<void>;
    readonly flag: boolean;
  }
  interface BadPort {
    noOptions(x: string): AsyncResult<number>;
    requiredOptions(o: CallOptions): AsyncResult<number>;
    optionsFirst(o: CallOptions | undefined, x?: string): AsyncResult<number>;
    plainPromise(o?: CallOptions): Promise<number>;
    syncResult(o?: CallOptions): Result<number>;
    wrongLast(x?: string): AsyncResult<number>;
  }

  it('accepts compliant ports', () => {
    expectTypeOf<AsyncViolations<GoodPort>>().toBeNever();
  });

  it('reports every non-compliant method', () => {
    expectTypeOf<AsyncViolations<BadPort>>().toEqualTypeOf<keyof BadPort>();
  });
});

describe('every async port method returns AsyncResult or ResultStream and takes CallOptions last', () => {
  it('git read ports (via ReadEngine)', () => {
    expectTypeOf<EngineViolations<ReadEngine>>().toBeNever();
  });

  it('git write ports (via WriteEngine)', () => {
    expectTypeOf<EngineViolations<WriteEngine>>().toBeNever();
  });

  it('git ports one by one', () => {
    expectTypeOf<AsyncViolations<RepositoryDiscoveryPort>>().toBeNever();
    expectTypeOf<AsyncViolations<GraphSourcePort>>().toBeNever();
    expectTypeOf<AsyncViolations<CommitLogPort>>().toBeNever();
    expectTypeOf<AsyncViolations<RefsPort>>().toBeNever();
    expectTypeOf<AsyncViolations<StatusPort>>().toBeNever();
    expectTypeOf<AsyncViolations<DiffPort>>().toBeNever();
    expectTypeOf<AsyncViolations<BlobPort>>().toBeNever();
    expectTypeOf<AsyncViolations<FileHistoryPort>>().toBeNever();
    expectTypeOf<AsyncViolations<ConfigPort>>().toBeNever();
    expectTypeOf<AsyncViolations<WorkingTreePort>>().toBeNever();
    expectTypeOf<AsyncViolations<CommitPort>>().toBeNever();
    expectTypeOf<AsyncViolations<BranchPort>>().toBeNever();
    expectTypeOf<AsyncViolations<TagPort>>().toBeNever();
    expectTypeOf<AsyncViolations<StashPort>>().toBeNever();
    expectTypeOf<AsyncViolations<ResetPort>>().toBeNever();
    expectTypeOf<AsyncViolations<RevertPort>>().toBeNever();
    expectTypeOf<AsyncViolations<RefUpdatePort>>().toBeNever();
    expectTypeOf<AsyncViolations<WorktreePort>>().toBeNever();
    expectTypeOf<AsyncViolations<SubmodulePort>>().toBeNever();
    expectTypeOf<AsyncViolations<HooksPort>>().toBeNever();
    expectTypeOf<AsyncViolations<MaintenancePort>>().toBeNever();
    expectTypeOf<AsyncViolations<GraphLayoutPort>>().toBeNever();
  });

  it('OS ports, with the documented synchronous exceptions', () => {
    expectTypeOf<AsyncViolations<Omit<FileSystemPort, 'exists'>>>().toBeNever();
    expectTypeOf<AsyncViolations<FileWatcherPort>>().toBeNever();
    expectTypeOf<AsyncViolations<Omit<DocumentStorePort, 'watch'>>>().toBeNever();
    expectTypeOf<AsyncViolations<HttpClientPort>>().toBeNever();
    expectTypeOf<AsyncViolations<GpgPort>>().toBeNever();

    // The exceptions: each still takes CallOptions last where it is asynchronous or cancellable.
    expectTypeOf<FileSystemPort['exists']>().returns.toEqualTypeOf<Promise<boolean>>();
    expectTypeOf<TakesCallOptionsLast<FileSystemPort['exists']>>().toEqualTypeOf<true>();
    expectTypeOf<ProcessSpawnerPort['spawn']>().returns.toEqualTypeOf<Result<ChildProcessHandle>>();
    expectTypeOf<TakesCallOptionsLast<ProcessSpawnerPort['spawn']>>().toEqualTypeOf<true>();
    expectTypeOf<DocumentStorePort['watch']>().returns.toEqualTypeOf<Release>();
  });

  it('synchronous OS ports take no CallOptions', () => {
    expectTypeOf<ClockPort>().toExtend<TimerSource>();
    expectTypeOf<ClockPort['setInterval']>().returns.toEqualTypeOf<Release>();
    expectTypeOf<ClockPort['monotonic']>().returns.toEqualTypeOf<number>();
    expectTypeOf<EnvPort['get']>().returns.toEqualTypeOf<string | undefined>();
    expectTypeOf<EnvPort['pathSeparator']>().toEqualTypeOf<':' | ';'>();
  });
});

describe('selected return types', () => {
  it('read ports', () => {
    expectTypeOf<RepositoryDiscoveryPort['discover']>().returns.toEqualTypeOf<
      AsyncResult<RepositoryInfo>
    >();
    expectTypeOf<RepositoryDiscoveryPort['head']>().returns.toEqualTypeOf<AsyncResult<HeadState>>();
    expectTypeOf<GraphSourcePort['stream']>().returns.toEqualTypeOf<ResultStream<ColumnarBatch>>();
    expectTypeOf<CommitLogPort['commit']>().returns.toEqualTypeOf<AsyncResult<Commit>>();
    expectTypeOf<CommitLogPort['search']>().returns.toEqualTypeOf<ResultStream<CommitSummary>>();
    expectTypeOf<CommitLogPort['mergeBase']>().returns.toEqualTypeOf<AsyncResult<Oid | null>>();
    expectTypeOf<RefsPort['list']>().returns.toEqualTypeOf<AsyncResult<readonly Ref[]>>();
    expectTypeOf<RefsPort['stashes']>().returns.toEqualTypeOf<AsyncResult<readonly StashRef[]>>();
    expectTypeOf<StatusPort['status']>().returns.toEqualTypeOf<AsyncResult<WorkingTreeStatus>>();
    expectTypeOf<DiffPort['summary']>().returns.toEqualTypeOf<AsyncResult<Diff>>();
    expectTypeOf<DiffPort['file']>().returns.toEqualTypeOf<AsyncResult<FileDiff>>();
    expectTypeOf<DiffPort['patch']>().returns.toEqualTypeOf<ResultStream<FileDiff>>();
    expectTypeOf<BlobPort['read']>().returns.toEqualTypeOf<AsyncResult<Blob>>();
    expectTypeOf<FileHistoryPort['history']>().returns.toEqualTypeOf<
      ResultStream<FileHistoryEntry>
    >();
    expectTypeOf<ConfigPort['get']>().returns.toEqualTypeOf<AsyncResult<string | null>>();
    expectTypeOf<ConfigPort['list']>().parameter(0).toEqualTypeOf<RepositoryInfo | null>();
  });

  it('write ports', () => {
    expectTypeOf<CommitPort['commit']>().returns.toEqualTypeOf<AsyncResult<Oid>>();
    expectTypeOf<BranchPort['checkout']>().returns.toEqualTypeOf<AsyncResult<HeadState>>();
    expectTypeOf<StashPort['push']>().returns.toEqualTypeOf<AsyncResult<StashRef | null>>();
    expectTypeOf<StashPort['rename']>().returns.toEqualTypeOf<AsyncResult<StashRef>>();
    expectTypeOf<StashPort['create']>().returns.toEqualTypeOf<AsyncResult<Oid | null>>();
    expectTypeOf<RefUpdatePort['commitTree']>().returns.toEqualTypeOf<AsyncResult<Oid>>();
    expectTypeOf<HooksPort['list']>().returns.toExtend<AsyncResult<readonly unknown[]>>();
    expectTypeOf<MaintenancePort['hasCommitGraph']>().returns.toEqualTypeOf<
      AsyncResult<{ readonly present: boolean; readonly changedPaths: boolean }>
    >();
  });

  it('RefUpdatePort.update distinguishes CAS, must-not-exist and unconditional', () => {
    expectTypeOf<RefUpdatePort['update']>().parameter(1).toEqualTypeOf<UpdatableRef>();
    expectTypeOf<RefUpdatePort['update']>().parameter(3).toEqualTypeOf<Oid | null | undefined>();
    expectTypeOf<'HEAD'>().toExtend<UpdatableRef>();
    expectTypeOf<RefName>().toExtend<UpdatableRef>();
    expectTypeOf<string>().not.toExtend<UpdatableRef>();
  });

  it('DocumentStorePort returns untrusted documents and CAS versions', () => {
    expectTypeOf<DocumentStorePort['read']>().returns.toEqualTypeOf<
      AsyncResult<VersionedDocument | null>
    >();
    expectTypeOf<VersionedDocument['doc']>().toBeUnknown();
    expectTypeOf<DocumentStorePort['write']>().parameter(2).toEqualTypeOf<number | null>();
    expectTypeOf<DocumentStorePort['write']>().returns.toEqualTypeOf<AsyncResult<number>>();
  });

  it('port parameters use branded domain types, not plain strings', () => {
    expectTypeOf<CommitLogPort['commit']>().parameter(0).toEqualTypeOf<RepositoryInfo>();
    expectTypeOf<string>().not.toExtend<Parameters<CommitLogPort['commit']>[1]>();
    expectTypeOf<string>().not.toExtend<Parameters<CommitLogPort['revParse']>[1]>();
    expectTypeOf<string>().not.toExtend<Parameters<DiffPort['file']>[2]>();
    expectTypeOf<string>().not.toExtend<Parameters<TagPort['delete']>[1]>();
    expectTypeOf<string>().not.toExtend<BranchDeleteOptions['name']>();
  });

  it('worktree paths are RepoPath, as Worktree.path reports them', () => {
    expectTypeOf<WorktreeAddOptions['path']>().toEqualTypeOf<RepoPath>();
    expectTypeOf<WorktreePort['remove']>().parameter(1).toEqualTypeOf<RepoPath>();
    expectTypeOf<WorktreePort['lock']>().parameter(1).toEqualTypeOf<RepoPath>();
    expectTypeOf<WorktreePort['unlock']>().parameter(1).toEqualTypeOf<RepoPath>();
    expectTypeOf<string>().not.toExtend<RepoPath>();
  });

  it('branch option objects are named types', () => {
    expectTypeOf<BranchPort['delete']>().parameter(1).toEqualTypeOf<BranchDeleteOptions>();
    expectTypeOf<BranchPort['rename']>().parameter(1).toEqualTypeOf<BranchRenameOptions>();
    expectTypeOf<BranchPort['setUpstream']>().parameter(1).toEqualTypeOf<UpstreamOptions>();
    expectTypeOf<UpstreamOptions['upstream']>().toEqualTypeOf<RefName | null>();
  });

  it('trailing optional arguments before CallOptions may be omitted', () => {
    const repo = {} as RepositoryInfo; // Test input: only the call shape is checked.
    expectTypeOf<StashPort['create']>().toBeCallableWith(repo);
    expectTypeOf<StashPort['create']>().toBeCallableWith(repo, [], {});
    expectTypeOf<SubmodulePort['init']>().toBeCallableWith(repo);
    expectTypeOf<RefsPort['list']>().toBeCallableWith(repo);
    expectTypeOf<RefUpdatePort['writeTree']>().toBeCallableWith(repo);
    // `clean` and `removeFromIndex` keep a required `paths` because an options object follows.
    expectTypeOf<WorkingTreePort['clean']>()
      .parameter(1)
      .toEqualTypeOf<readonly Pathspec[] | undefined>();
  });
});

describe('engine projections', () => {
  it('ReadEngine has exactly the read ports and capabilities, all required', () => {
    expectTypeOf<keyof ReadEngine>().toEqualTypeOf<ReadEngineKey>();
    expectTypeOf<RequiredKeys<ReadEngine>>().toEqualTypeOf<keyof ReadEngine>();
    expectTypeOf<ReadEngine['discovery']>().toEqualTypeOf<RepositoryDiscoveryPort>();
    expectTypeOf<ReadEngine['capabilities']>().toEqualTypeOf<GitCapabilities>();
  });

  it('WriteEngine has exactly the Round 1 write ports, all required and non-undefined', () => {
    expectTypeOf<keyof WriteEngine>().toEqualTypeOf<WriteEngineKey>();
    expectTypeOf<RequiredKeys<WriteEngine>>().toEqualTypeOf<keyof WriteEngine>();
    expectTypeOf<WriteEngine['stash']>().toEqualTypeOf<StashPort>();
    expectTypeOf<WriteEngine['refUpdate']>().toEqualTypeOf<RefUpdatePort>();
  });

  it('optional (write and later-wave) members never appear in ReadEngine', () => {
    expectTypeOf<Extract<OptionalKeys<GitEngine>, keyof ReadEngine>>().toBeNever();
    expectTypeOf<Extract<keyof WriteEngine, keyof ReadEngine>>().toBeNever();
    expectTypeOf<OptionalKeys<GitEngine>>().toEqualTypeOf<keyof WriteEngine>();
    expectTypeOf<RequiredKeys<GitEngine>>().toEqualTypeOf<keyof ReadEngine | 'dispose'>();
  });

  it('GitEngine is partitioned into read, write and dispose', () => {
    expectTypeOf<keyof GitEngine>().toEqualTypeOf<
      keyof ReadEngine | keyof WriteEngine | 'dispose'
    >();
    expectTypeOf<GitEngine['dispose']>().returns.toEqualTypeOf<Promise<void>>();
  });

  it('a read engine plus dispose is a GitEngine; a full engine satisfies both projections', () => {
    expectTypeOf<ReadEngine & { dispose(): Promise<void> }>().toExtend<GitEngine>();
    expectTypeOf<ReadEngine & WriteEngine & { dispose(): Promise<void> }>().toExtend<GitEngine>();
    expectTypeOf<GitEngine>().toExtend<ReadEngine>();
    expectTypeOf<GitEngine>().not.toExtend<WriteEngine>();
  });
});

describe('ColumnarBatch', () => {
  it('stores columns as typed arrays', () => {
    expectTypeOf<ColumnarBatch['oids']>().toEqualTypeOf<Uint8Array>();
    expectTypeOf<ColumnarBatch['parentOffsets']>().toEqualTypeOf<Uint32Array>();
    expectTypeOf<ColumnarBatch['parentOids']>().toEqualTypeOf<Uint8Array>();
    expectTypeOf<ColumnarBatch['authorTimes']>().toEqualTypeOf<Float64Array>();
    expectTypeOf<ColumnarBatch['isMerge']>().toEqualTypeOf<Uint8Array>();
    expectTypeOf<ColumnarBatch['oidLen']>().toEqualTypeOf<20 | 32>();
    expectTypeOf<ColumnarBatch['subjects']>().toEqualTypeOf<readonly string[]>();
  });

  it('is read-only', () => {
    expectTypeOf<Readonly<ColumnarBatch>>().toEqualTypeOf<ColumnarBatch>();
  });

  it('LaneRows are typed arrays', () => {
    expectTypeOf<LaneRows['lane']>().toEqualTypeOf<Uint16Array>();
    expectTypeOf<LaneRows['color']>().toEqualTypeOf<Uint16Array>();
    expectTypeOf<LaneRows['edgeOffsets']>().toEqualTypeOf<Uint32Array>();
    expectTypeOf<LaneRows['edges']>().toEqualTypeOf<Uint32Array>();
  });
});

// domain/graph and git-cli-parsers may not import ports, so they declare these shapes
// themselves (index.ts, note 7). Ports may import domain, so the match is pinned here.
describe('structural shapes shared with domain/graph', () => {
  it('ColumnarBatch, LaneRows and LaneLayoutOptions are the same type on both sides', () => {
    expectTypeOf<DomainColumnarBatch>().toEqualTypeOf<ColumnarBatch>();
    expectTypeOf<DomainLaneRows>().toEqualTypeOf<LaneRows>();
    expectTypeOf<DomainLaneLayoutOptions>().toEqualTypeOf<LaneLayoutOptions>();
  });

  it('a domain GraphQuery (what resolveGraphQuery returns) is a ports GraphQuery', () => {
    expectTypeOf<DomainGraphQuery>().toExtend<GraphQuery>();
  });

  it('the commit graph store and its author table satisfy GraphStoreView and AuthorLookup', () => {
    expectTypeOf<AuthorTable>().toExtend<AuthorLookup>();
    expectTypeOf<DomainGraphStoreView>().toExtend<GraphStoreView>();
    expectTypeOf<CommitGraphStore>().toExtend<GraphStoreView>();
    expectTypeOf<GraphLayoutPort['extend']>().parameter(0).toEqualTypeOf<GraphStoreView>();
  });
});

describe('specifications', () => {
  it('DiffSpec is a closed discriminated union', () => {
    expectTypeOf<DiffSpecKind>().toEqualTypeOf<
      'worktree' | 'index' | 'head' | 'commit' | 'range' | 'stash' | 'commitVsWorktree'
    >();
    // Exhaustiveness: this compiles only while every kind is handled.
    const describeSpec = (spec: DiffSpec): string => {
      switch (spec.kind) {
        case 'worktree':
        case 'index':
        case 'head':
          return spec.kind;
        case 'commit':
          return spec.oid;
        case 'range':
          return `${spec.from}..${spec.to}`;
        case 'stash':
          return String(spec.index);
        case 'commitVsWorktree':
          return spec.oid;
        default:
          return assertNever(spec);
      }
    };
    expectTypeOf(describeSpec).returns.toEqualTypeOf<string>();
    expectTypeOf<Extract<DiffSpec, { kind: 'commit' }>['parent']>().toEqualTypeOf<
      Oid | 'first' | 'all' | undefined
    >();
  });

  it('Pathspec magic is a closed union', () => {
    expectTypeOf<NonNullable<Pathspec['magic']>>().toEqualTypeOf<
      'literal' | 'glob' | 'exclude' | 'top' | 'icase'
    >();
  });
});

describe('engineHas', () => {
  it('narrows the checked member to required, leaves others optional', () => {
    const check = (engine: GitEngine): void => {
      expectTypeOf(engine.stash).toEqualTypeOf<StashPort | undefined>();
      if (engineHas(engine, 'stash')) {
        expectTypeOf(engine.stash).toEqualTypeOf<StashPort>();
        expectTypeOf(engine.commit).toEqualTypeOf<CommitPort | undefined>();
      }
      if (engineHas(engine, 'commit') && engineHas(engine, 'refUpdate')) {
        expectTypeOf(engine.commit).toEqualTypeOf<CommitPort>();
        expectTypeOf(engine.refUpdate).toEqualTypeOf<RefUpdatePort>();
      }
    };
    expectTypeOf(check).toBeFunction();
  });

  it('accepts only GitEngine member names', () => {
    expectTypeOf(engineHas).parameter(1).toEqualTypeOf<keyof GitEngine>();
    // @ts-expect-error -- not a member of GitEngine
    engineHas({} as GitEngine, 'rebase');
  });

  it('a narrowed engine is assignable to a Pick of the member', () => {
    const use = (engine: GitEngine): Pick<WriteEngine, 'tag'> | undefined =>
      engineHas(engine, 'tag') ? engine : undefined;
    expectTypeOf(use).returns.toEqualTypeOf<Pick<WriteEngine, 'tag'> | undefined>();
  });
});
