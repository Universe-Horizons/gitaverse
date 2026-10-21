/** Arbitraries for chunkings, model-based command sequences and watcher event streams. */
import * as fc from 'fast-check';

import { arbRepoRelativePath } from './paths.js';

/** Random chunkings of `bytes` (empty chunks included); chunks concatenate back to `bytes`. */
export function arbChunking(bytes: Uint8Array): fc.Arbitrary<readonly Uint8Array[]> {
  return fc
    .array(fc.integer({ min: 0, max: bytes.length }), { maxLength: Math.min(64, bytes.length + 2) })
    .map((points) => {
      const sorted = points.slice().sort((a, b) => a - b);
      const out: Uint8Array[] = [];
      let prev = 0;
      for (const p of sorted) {
        out.push(bytes.slice(prev, p));
        prev = p;
      }
      out.push(bytes.slice(prev));
      return out;
    });
}

/**
 * An abstract repository command for model-based undo/redo properties. Names come from small
 * pools so commands interact (checkout of a created branch, deletion of a checked-out one...);
 * the test maps each to an API command and skips the ones its model rejects.
 */
export type ModelCommand =
  | {
      readonly type: 'commit';
      readonly message: string;
      readonly files: Readonly<Record<string, string | null>>;
    }
  | { readonly type: 'branch.create'; readonly name: string }
  | { readonly type: 'branch.delete'; readonly name: string }
  | { readonly type: 'checkout'; readonly target: string }
  | { readonly type: 'tag.create'; readonly name: string; readonly annotated: boolean }
  | { readonly type: 'tag.delete'; readonly name: string }
  | { readonly type: 'stash.push'; readonly files: Readonly<Record<string, string>> }
  | { readonly type: 'stash.pop' }
  | { readonly type: 'reset'; readonly mode: 'soft' | 'mixed' | 'hard'; readonly steps: number }
  | { readonly type: 'stage'; readonly files: Readonly<Record<string, string | null>> }
  | { readonly type: 'undo' }
  | { readonly type: 'redo' };

const branchPool = ['main', 'feature', 'topic/a', 'release'];
const tagPool = ['v1', 'v2', 'rc'];
const filePool = ['README.md', 'src/a.ts', 'src/b.ts', 'docs/guide.md', 'with space.txt'];

const arbFiles = (allowDelete: boolean): fc.Arbitrary<Readonly<Record<string, string | null>>> =>
  fc.dictionary(
    fc.constantFrom(...filePool),
    allowDelete
      ? fc.option(fc.string({ maxLength: 12 }), { nil: null, freq: 4 })
      : fc.string({ maxLength: 12 }),
    { minKeys: 1, maxKeys: 3 },
  );

/** One {@link ModelCommand}. */
export const arbModelCommand: fc.Arbitrary<ModelCommand> = fc.oneof(
  {
    weight: 4,
    arbitrary: fc.record({
      type: fc.constant('commit' as const),
      message: fc.string({ minLength: 1, maxLength: 20 }),
      files: arbFiles(true),
    }),
  },
  {
    weight: 2,
    arbitrary: fc.record({
      type: fc.constant('branch.create' as const),
      name: fc.constantFrom(...branchPool),
    }),
  },
  {
    weight: 1,
    arbitrary: fc.record({
      type: fc.constant('branch.delete' as const),
      name: fc.constantFrom(...branchPool),
    }),
  },
  {
    weight: 2,
    arbitrary: fc.record({
      type: fc.constant('checkout' as const),
      target: fc.constantFrom(...branchPool),
    }),
  },
  {
    weight: 1,
    arbitrary: fc.record({
      type: fc.constant('tag.create' as const),
      name: fc.constantFrom(...tagPool),
      annotated: fc.boolean(),
    }),
  },
  {
    weight: 1,
    arbitrary: fc.record({
      type: fc.constant('tag.delete' as const),
      name: fc.constantFrom(...tagPool),
    }),
  },
  {
    weight: 1,
    arbitrary: fc.record({
      type: fc.constant('stash.push' as const),
      files: fc.dictionary(fc.constantFrom(...filePool), fc.string({ maxLength: 12 }), {
        minKeys: 1,
        maxKeys: 2,
      }),
    }),
  },
  { weight: 1, arbitrary: fc.constant({ type: 'stash.pop' as const }) },
  {
    weight: 1,
    arbitrary: fc.record({
      type: fc.constant('reset' as const),
      mode: fc.constantFrom('soft' as const, 'mixed' as const, 'hard' as const),
      steps: fc.integer({ min: 1, max: 2 }),
    }),
  },
  {
    weight: 2,
    arbitrary: fc.record({ type: fc.constant('stage' as const), files: arbFiles(true) }),
  },
  { weight: 3, arbitrary: fc.constant({ type: 'undo' as const }) },
  { weight: 2, arbitrary: fc.constant({ type: 'redo' as const }) },
);

/** Sequences of up to `maxLength` (default 20) commands. */
export function arbCommandSequence(maxLength = 20): fc.Arbitrary<readonly ModelCommand[]> {
  return fc.array(arbModelCommand, { maxLength });
}

/** One batch a watcher delivers. */
export interface WatcherEvent {
  readonly target: 'gitDir' | 'worktree';
  /** Native absolute paths under the corresponding root. */
  readonly paths: readonly string[];
  readonly overflow: boolean;
}

const gitDirPaths = [
  'HEAD',
  'index',
  'index.lock',
  'ORIG_HEAD',
  'FETCH_HEAD',
  'MERGE_HEAD',
  'CHERRY_PICK_HEAD',
  'REVERT_HEAD',
  'packed-refs',
  'config',
  'refs/heads/main',
  'refs/heads/main.lock',
  'refs/heads/feature/x',
  'refs/tags/v1',
  'refs/remotes/origin/main',
  'refs/stash',
  'logs/HEAD',
  'logs/refs/heads/main',
  'objects/ab/cdef0123456789',
  'objects/pack/pack-1.pack',
  'rebase-merge/done',
  'sequencer/todo',
  'worktrees/wt-1/HEAD',
  'git-averse/journal',
];

/** Options of {@link arbWatcherEvents}. */
export interface WatcherEventsOptions {
  readonly gitDir?: string;
  readonly worktree?: string;
  readonly maxEvents?: number;
}

/**
 * Sequences of watcher batches mixing git-dir paths (HEAD, index and locks, refs, logs,
 * objects, operation state), worktree paths (any characters) and overflow batches.
 */
export function arbWatcherEvents(
  o: WatcherEventsOptions = {},
): fc.Arbitrary<readonly WatcherEvent[]> {
  const gitDir = (o.gitDir ?? '/repo/.git').replace(/[\\/]+$/, '');
  const worktree = (o.worktree ?? '/repo').replace(/[\\/]+$/, '');
  const sep = gitDir.includes('\\') ? '\\' : '/';
  const join = (root: string, rel: string): string =>
    `${root}${sep}${sep === '\\' ? rel.replaceAll('/', '\\') : rel}`;
  const gitBatch = fc.record({
    target: fc.constant('gitDir' as const),
    paths: fc.array(
      fc.constantFrom(...gitDirPaths).map((p) => join(gitDir, p)),
      { maxLength: 5 },
    ),
    overflow: fc.constant(false),
  });
  const wtBatch = fc.record({
    target: fc.constant('worktree' as const),
    paths: fc.array(
      arbRepoRelativePath({ maxDepth: 3 }).map((p) => join(worktree, p)),
      { maxLength: 5 },
    ),
    overflow: fc.constant(false),
  });
  const overflow = fc.record({
    target: fc.constantFrom('gitDir' as const, 'worktree' as const),
    paths: fc.constant<readonly string[]>([]),
    overflow: fc.constant(true),
  });
  return fc.array(
    fc.oneof(
      { weight: 5, arbitrary: gitBatch },
      { weight: 4, arbitrary: wtBatch },
      { weight: 1, arbitrary: overflow },
    ),
    { maxLength: o.maxEvents ?? 15 },
  );
}
