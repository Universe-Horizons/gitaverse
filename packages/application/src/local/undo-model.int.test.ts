/**
 * Model-based property test over the local handler set on real repositories: random sequences
 * of commands (with worktree edits before some of them), undo and redo. Invariants:
 *
 * - a failed command changes nothing;
 * - undo of the newest command restores exactly the `observableState` before it, redo exactly
 *   the state after it (commands that rewrite worktree files restore them from the backup);
 *   worktree edits made later (before another command) are external changes no undo reverts,
 *   so once one happened only HEAD, refs and index are compared for older entries;
 * - undo/redo with nothing to undo/redo answer `NotFound`.
 *
 * `FC_NUM_RUNS` raises the number of runs (nightly); each run builds a fresh repository.
 */
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';

import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { openLocalStack, type LocalStack } from '@git-averse/application-testing';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type ObservableState,
} from '@git-averse/git-fixtures';
import type { Result } from '@git-averse/kernel';

import type { CommandResult } from '../commands/index.js';

import type { LocalCommandKind, LocalCommandParams } from './types.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const files = ['a.txt', 'b.txt', 'dir/c.txt'] as const;
const branches = ['main', 'feature', 'topic'] as const;
const tags = ['v1', 'v2'] as const;
const revs = ['HEAD', 'HEAD~1', 'main', 'feature'] as const;

interface Edit {
  readonly file: (typeof files)[number];
  readonly content: string;
}

/** A command with its parameters (and an optional worktree edit made just before it). */
interface Step {
  readonly kind: 'command';
  readonly type: LocalCommandKind;
  readonly params: unknown;
  readonly edit?: Edit;
}

type Action = Step | { readonly kind: 'undo' } | { readonly kind: 'redo' };

const arbEdit: fc.Arbitrary<Edit> = fc.record({
  file: fc.constantFrom(...files),
  content: fc.constantFrom('x\n', 'y\n', 'z z\n', 'line 1\nline 2\n'),
});

function step<K extends LocalCommandKind>(
  type: K,
  params: fc.Arbitrary<LocalCommandParams[K]>,
  edit = false,
): fc.Arbitrary<Action> {
  return edit
    ? fc
        .record({ params, edit: fc.option(arbEdit, { nil: undefined }) })
        .map(({ params: p, edit: e }) => ({
          kind: 'command' as const,
          type,
          params: p,
          ...(e === undefined ? {} : { edit: e }),
        }))
    : params.map((p) => ({ kind: 'command' as const, type, params: p }));
}

const someFiles = fc.subarray([...files], { minLength: 1 });

const arbAction: fc.Arbitrary<Action> = fc.oneof(
  { weight: 6, arbitrary: fc.constant({ kind: 'undo' as const }) },
  { weight: 4, arbitrary: fc.constant({ kind: 'redo' as const }) },
  step(
    'stage',
    fc.oneof(
      fc.constant({ paths: 'all' as const }),
      someFiles.map((paths) => ({ paths })),
    ),
    true,
  ),
  step('unstage', fc.constant({ paths: 'all' as const }), true),
  step(
    'discard',
    someFiles.map((paths) => ({
      target: { kind: 'paths' as const, paths },
      staged: false,
      untracked: false,
      ignored: false,
    })),
    true,
  ),
  step(
    'commit',
    fc.constantFrom('c1', 'c2').map((message) => ({
      message,
      amend: false,
      noVerify: false,
      coAuthors: [],
      allowEmpty: true,
    })),
    true,
  ),
  step(
    'commit',
    fc.constant({
      message: 'amended',
      amend: true,
      noVerify: false,
      coAuthors: [],
      allowEmpty: true,
    }),
  ),
  step(
    'branch.create',
    fc.record({
      name: fc.constantFrom(...branches),
      startPoint: fc.constantFrom(...revs),
      force: fc.boolean(),
      track: fc.constant(false),
    }),
  ),
  step(
    'branch.delete',
    fc.record({
      names: fc.constantFrom(...branches).map((b) => [b]),
      force: fc.constant(true),
      remote: fc.constant(false),
    }),
  ),
  step(
    'branch.rename',
    fc.record({
      from: fc.constantFrom(...branches),
      to: fc.constantFrom(...branches),
      force: fc.boolean(),
    }),
  ),
  step(
    'branch.checkout',
    fc.record({
      target: fc.constantFrom(...branches, 'HEAD~1'),
      policy: fc.constantFrom('refuse' as const, 'force' as const),
      detach: fc.boolean(),
    }),
    true,
  ),
  step(
    'tag.create',
    fc.record({
      name: fc.constantFrom(...tags),
      target: fc.constantFrom(...revs),
      force: fc.boolean(),
      message: fc.option(fc.constant('notes'), { nil: undefined }),
    }),
  ),
  step(
    'tag.delete',
    fc.constantFrom(...tags).map((t) => ({ names: [t] })),
  ),
  step('tag.move', fc.record({ name: fc.constantFrom(...tags), target: fc.constantFrom(...revs) })),
  step('tag.rename', fc.record({ from: fc.constantFrom(...tags), to: fc.constantFrom(...tags) })),
  step(
    'stash.push',
    fc.record({
      includeUntracked: fc.constant(false),
      keepIndex: fc.boolean(),
      staged: fc.constant(false),
    }),
    true,
  ),
  step('stash.drop', fc.constant({ indices: [0] })),
  step('stash.rename', fc.constant({ index: 0, message: 'renamed stash' })),
  step(
    'reset',
    fc.record({
      target: fc.constantFrom(...revs),
      mode: fc.constantFrom('soft' as const, 'mixed' as const, 'hard' as const, 'keep' as const),
    }),
    true,
  ),
  step('revert', fc.constant({ oids: ['HEAD'], noCommit: false }), true),
  step(
    'ignore.add',
    fc.record({
      pattern: fc.constantFrom('*.log', 'tmp/'),
      file: fc.constantFrom('root' as const, 'exclude' as const),
    }),
  ),
);

/** Sanity counters: the property must exercise journaled commands, undos and redos. */
const exercised = { journaled: 0, undone: 0, redone: 0, refused: 0, types: new Set<string>() };

interface ModelEntry {
  readonly before: ObservableState;
  readonly after: ObservableState;
  /** The edit count when the command ran (its own edit included). */
  readonly epoch: number;
}

/** The state to compare: everything, or HEAD/refs/index once later edits happened. */
function comparable(st: ObservableState, exact: boolean): unknown {
  return exact ? st : { head: st.head, refs: st.refs, index: st.index };
}

async function runAction(s: LocalStack, a: Step): Promise<Result<CommandResult>> {
  if (a.type === 'revert') {
    const head = new TextDecoder().decode((await s.repo.git(['rev-parse', 'HEAD'])).stdout).trim();
    return s.executor.run(s.session, { type: 'revert', params: { oids: [head], noCommit: false } });
  }
  return s.executor.run(s.session, { type: a.type, params: a.params });
}

async function play(actions: readonly Action[]): Promise<void> {
  const s = await openLocalStack(
    RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n', 'b.txt': 'b\n', 'dir/c.txt': 'c\n' } })
      .commit('b', { files: { 'a.txt': 'a2\n' } })
      .branch('feature')
      .tag('v1', { at: 'a' })
      .commit('c', { files: { 'b.txt': 'b3\n' } })
      .files({ 'dir/c.txt': 'stashed\n' })
      .exec(['stash', 'push', '-q', '-m', 'seed']),
  );
  try {
    const done: ModelEntry[] = [];
    const undone: ModelEntry[] = [];
    let epoch = 0;
    for (const a of actions) {
      if (a.kind === 'undo') {
        const top = done.pop();
        const current = await s.state();
        const r = await s.undo();
        if (top === undefined) {
          expect(r.ok ? 'ok' : r.error.code).toBe('NotFound');
          continue;
        }
        if (!r.ok && r.error.code === 'UndoConflict' && top.epoch !== epoch) {
          // A later edit is in the way (e.g. re-applying a stash over it): refused, unchanged.
          expect(await s.state()).toEqual(current);
          exercised.refused++;
          done.push(top);
          continue;
        }
        expect(r.ok, r.ok ? '' : `${r.error.code} ${r.error.message.fallback}`).toBe(true);
        expect(comparable(await s.state(), top.epoch === epoch)).toEqual(
          comparable(top.before, top.epoch === epoch),
        );
        exercised.undone++;
        undone.push(top);
        continue;
      }
      if (a.kind === 'redo') {
        const top = undone.pop();
        const r = await s.redo();
        if (top === undefined) {
          expect(r.ok ? 'ok' : r.error.code).toBe('NotFound');
          continue;
        }
        expect(r.ok, r.ok ? '' : `${r.error.code} ${r.error.message.fallback}`).toBe(true);
        expect(comparable(await s.state(), top.epoch === epoch)).toEqual(
          comparable(top.after, top.epoch === epoch),
        );
        exercised.redone++;
        done.push(top);
        continue;
      }
      let restoreEdit: (() => Promise<void>) | undefined;
      if (a.edit !== undefined) {
        const path = join(s.repo.path, a.edit.file);
        const previous = await readFile(path).catch(() => undefined);
        await mkdir(dirname(path), { recursive: true });
        await writeFile(path, a.edit.content);
        epoch++;
        restoreEdit = async () => {
          epoch--;
          // Only reached when the command failed and changed nothing: put the file back.
          if (previous === undefined) await rm(path, { force: true });
          else await writeFile(path, previous);
        };
      }
      const before = await s.state();
      const r = await runAction(s, a);
      const after = await s.state();
      if (!r.ok) {
        expect(after, `${a.type} failed with ${r.error.code} but changed the repository`).toEqual(
          before,
        );
        await restoreEdit?.();
        continue;
      }
      if (r.value.journalEntryId === undefined) {
        // Not journaled (nothing to stash): the history continues unchanged when nothing moved.
        expect(after).toEqual(before);
        continue;
      }
      exercised.journaled++;
      exercised.types.add(a.type);
      done.push({ before, after, epoch });
      undone.length = 0;
    }
  } finally {
    await s.dispose();
  }
}

describe('undo model over the local handlers', () => {
  it('random command/undo/redo sequences restore observableState exactly', async () => {
    await fc.assert(
      fc.asyncProperty(fc.array(arbAction, { minLength: 1, maxLength: 10 }), (actions) =>
        play(actions),
      ),
      { numRuns: Number(process.env['FC_NUM_RUNS'] ?? '12'), endOnFailure: true },
    );
    expect(exercised.journaled).toBeGreaterThan(0);
    expect(exercised.undone).toBeGreaterThan(0);
  }, 600_000);
});
