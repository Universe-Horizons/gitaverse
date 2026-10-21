/**
 * Stash and history-safety commands on real repositories, each with undo/redo against
 * `observableState`: stash push (partial, keep-index, untracked), apply, pop, drop (bulk),
 * applyPaths and rename keeping the order; reset in every mode; revert incl. merges.
 */
import { existsSync } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { openLocalStack, type LocalStack } from '@git-averse/application-testing';
import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';

import { expectErr, expectOk, roundTrip } from './__fixtures__/checks.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: LocalStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

async function open(
  build?: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
) {
  const base = RepoFixture.in(env)
    .commit('a', { files: { 'a.txt': 'a\n', 'b.txt': 'b\n', 'c.txt': 'c\n' } })
    .commit('b', { files: { 'a.txt': 'a2\n' } })
    .commit('c', { files: { 'b.txt': 'b3\n' } });
  const s = await openLocalStack(build === undefined ? base : build(base));
  stacks.push(s);
  return s;
}

const text = async (s: LocalStack, args: string[]) =>
  new TextDecoder().decode((await s.repo.git(args)).stdout).trim();
const read = (s: LocalStack, rel: string) => readFile(join(s.repo.path, rel), 'utf8');
const write = (s: LocalStack, rel: string, t: string) => writeFile(join(s.repo.path, rel), t);
const stashes = (s: LocalStack) => text(s, ['stash', 'list', '--format=%H %gs']);

/** Three stash entries `one` (stash@{2}), `two`, `three` (stash@{0}). */
async function withStashes(s: LocalStack): Promise<void> {
  for (const [i, name] of ['one', 'two', 'three'].entries()) {
    await write(s, 'c.txt', `c ${String(i)}\n`);
    await s.repo.git(['stash', 'push', '-q', '-m', name]);
  }
}

describe('stash', () => {
  it('pushes everything; undo re-applies (index included) and drops the entry', async () => {
    const s = await open();
    await write(s, 'a.txt', 'staged\n');
    await s.repo.git(['add', 'a.txt']);
    await write(s, 'b.txt', 'unstaged\n');
    const { value } = await roundTrip(
      s,
      () => s.services.stash.push(s.session, { message: 'wip' }),
      {
        afterRun: async () => {
          expect(await read(s, 'b.txt')).toBe('b3\n');
        },
        afterUndo: async () => {
          expect(await read(s, 'b.txt')).toBe('unstaged\n');
          expect(await stashes(s)).toBe('');
        },
      },
    );
    // Redo keeps the entry the journal recorded.
    expect(await stashes(s)).toBe(`${value.oid ?? ''} On main: wip`);
  });

  it('pushes selected paths and untracked files only', async () => {
    const s = await open();
    await write(s, 'a.txt', 'one\n');
    await write(s, 'b.txt', 'two\n');
    await write(s, 'new.txt', 'untracked\n');
    await roundTrip(s, () => s.services.stash.push(s.session, { paths: ['a.txt'] }), {
      afterRun: async () => {
        expect(await read(s, 'b.txt')).toBe('two\n');
      },
    });
    expectOk(await s.undo());
    await roundTrip(s, () => s.services.stash.push(s.session, { includeUntracked: true }), {
      afterRun: () => {
        expect(existsSync(s.abs('new.txt'))).toBe(false);
      },
      afterUndo: async () => {
        expect(await read(s, 'new.txt')).toBe('untracked\n');
      },
    });
  });

  it('pushes with keep-index; undo restores staged and unstaged parts', async () => {
    const s = await open();
    await write(s, 'a.txt', 'staged\n');
    await s.repo.git(['add', 'a.txt']);
    await write(s, 'b.txt', 'unstaged\n');
    await roundTrip(s, () => s.services.stash.push(s.session, { keepIndex: true }), {
      afterRun: async () => {
        expect(await read(s, 'a.txt')).toBe('staged\n');
        expect(await read(s, 'b.txt')).toBe('b3\n');
      },
    });
  });

  it('reports nothing to stash as a null entry', async () => {
    const s = await open();
    const r = expectOk(await s.services.stash.push(s.session));
    expect(r.value.oid).toBeNull();
    expectOk(await s.undo());
  });

  it('applies an entry; undo restores the worktree (dirty files included)', async () => {
    const s = await open();
    await withStashes(s);
    await write(s, 'a.txt', 'dirty before apply\n');
    await roundTrip(s, () => s.services.stash.apply(s.session, 1), {
      afterRun: async () => {
        expect(await read(s, 'c.txt')).toBe('c 1\n');
      },
      afterUndo: async () => {
        expect(await read(s, 'c.txt')).toBe('c\n');
        expect(await read(s, 'a.txt')).toBe('dirty before apply\n');
      },
    });
  });

  it('pops a middle entry; undo puts it back at its position with its object id', async () => {
    const s = await open();
    await withStashes(s);
    const list = await stashes(s);
    await roundTrip(s, () => s.services.stash.pop(s.session, 1), {
      afterRun: async () => {
        expect((await stashes(s)).split('\n')).toHaveLength(2);
      },
      afterUndo: async () => {
        expect(await stashes(s)).toBe(list);
      },
    });
  });

  it('drops several entries (bulk); undo restores the exact list', async () => {
    const s = await open();
    await withStashes(s);
    const list = await stashes(s);
    await roundTrip(s, () => s.services.stash.drop(s.session, [0, 2]), {
      afterRun: async () => {
        expect(await stashes(s)).toMatch(/On main: two$/);
      },
      afterUndo: async () => {
        expect(await stashes(s)).toBe(list);
      },
    });
    expectErr(await s.services.stash.drop(s.session, [7]), 'NotFound');
  });

  it('applies single paths from an entry; undo restores them', async () => {
    const s = await open();
    await write(s, 'a.txt', 'stashed a\n');
    await write(s, 'b.txt', 'stashed b\n');
    await s.repo.git(['stash', 'push', '-q']);
    await roundTrip(s, () => s.services.stash.applyPaths(s.session, 0, ['b.txt']), {
      afterRun: async () => {
        expect(await read(s, 'b.txt')).toBe('stashed b\n');
        expect(await read(s, 'a.txt')).toBe('a2\n');
      },
    });
  });

  it('renames an entry in place; undo restores the original entry and order', async () => {
    const s = await open();
    await withStashes(s);
    const list = await stashes(s);
    await roundTrip(s, () => s.services.stash.rename(s.session, 1, 'renamed'), {
      changes: false,
      afterRun: async () => {
        const lines = (await stashes(s)).split('\n');
        expect(lines[1]).toMatch(/ renamed$/);
        expect(lines[0]).toMatch(/three$/);
        expect(lines[2]).toMatch(/one$/);
      },
      afterUndo: async () => {
        expect(await stashes(s)).toBe(list);
      },
    });
  });
});

describe('reset', () => {
  for (const mode of ['soft', 'mixed', 'hard', 'keep'] as const) {
    it(`resets (${mode}) and undoes it`, async () => {
      const s = await open();
      await write(s, 'c.txt', 'dirty c\n');
      const { value } = await roundTrip(
        s,
        () => s.services.history.reset(s.session, 'HEAD~2', mode),
        {
          afterUndo: async () => {
            expect(await read(s, 'c.txt')).toBe('dirty c\n');
          },
        },
      );
      expect(value).toEqual({ from: s.repo.oid('c'), to: s.repo.oid('a') });
    });
  }

  it('hard reset discards staged and untracked-safe changes; undo restores them', async () => {
    const s = await open();
    await write(s, 'a.txt', 'staged\n');
    await s.repo.git(['add', 'a.txt']);
    await write(s, 'a.txt', 'staged then edited\n');
    await write(s, 'untracked.txt', 'stays\n');
    await roundTrip(s, () => s.services.history.reset(s.session, 'HEAD', 'hard'), {
      afterRun: async () => {
        expect(await read(s, 'a.txt')).toBe('a2\n');
        expect(await read(s, 'untracked.txt')).toBe('stays\n');
      },
      afterUndo: async () => {
        expect(await read(s, 'a.txt')).toBe('staged then edited\n');
      },
    });
  });

  it('keep refuses when local changes would be overwritten', async () => {
    const s = await open();
    await write(s, 'b.txt', 'local\n');
    expectErr(await s.services.history.reset(s.session, 'HEAD~2', 'keep'), 'WouldOverwrite');
    expect(await read(s, 'b.txt')).toBe('local\n');
  });

  it('warns before dropping published commits; not when moving forward', async () => {
    const s = await open();
    await s.repo.git(['update-ref', 'refs/remotes/origin/main', 'HEAD']);
    const back = expectOk(await s.services.history.reset(s.session, 'HEAD~1', 'mixed'));
    expect(back.warnings.map((w) => w.code)).toEqual(['reset.dropsPublished']);
    const forward = expectOk(await s.services.history.reset(s.session, s.repo.oid('c'), 'mixed'));
    expect(forward.warnings).toEqual([]);
  });

  it('warns when a published commit lies below unpublished local commits', async () => {
    const s = await open();
    // origin/main is at `b`; `c` is local only. Dropping both drops the published `b`.
    await s.repo.git(['update-ref', 'refs/remotes/origin/main', s.repo.oid('b')]);
    const local = expectOk(await s.services.history.reset(s.session, 'HEAD~1', 'soft'));
    expect(local.warnings).toEqual([]);
    await s.repo.git(['reset', '-q', '--soft', s.repo.oid('c')]);
    const below = expectOk(await s.services.history.reset(s.session, 'HEAD~2', 'soft'));
    expect(below.warnings.map((w) => w.code)).toEqual(['reset.dropsPublished']);
    expect(below.warnings[0]?.details).toEqual({ commits: s.repo.oid('b') });
  });

  it('works on a detached HEAD', async () => {
    const s = await open();
    await s.repo.git(['checkout', '-q', '--detach']);
    await roundTrip(s, () => s.services.history.reset(s.session, 'HEAD~1', 'hard'));
  });
});

describe('revert', () => {
  it('reverts a commit; undo removes the revert commit, redo keeps the recorded commit', async () => {
    const s = await open();
    const { value } = await roundTrip(
      s,
      () => s.services.history.revert(s.session, [s.repo.oid('b') as never]),
      {
        afterRun: async () => {
          expect(await read(s, 'a.txt')).toBe('a\n');
        },
      },
    );
    expect(await text(s, ['rev-parse', 'HEAD'])).toBe(value.head);
  });

  it('reverts several commits without committing; the revert stays in progress until committed', async () => {
    const s = await open();
    await write(s, 'c.txt', 'unrelated dirty\n');
    const before = await s.state();
    expectOk(
      await s.services.history.revert(s.session, [s.repo.oid('c'), s.repo.oid('b')] as never[], {
        noCommit: true,
      }),
    );
    const reverted = await s.state();
    expect(await read(s, 'a.txt')).toBe('a\n');
    // Like git, the revert is in progress: undo waits until it is concluded.
    expectErr(await s.undo(), 'OperationInProgress');
    expectOk(await s.services.commit.commit(s.session, { message: 'Revert b and c' }));
    expectOk(await s.undo());
    expect((await s.state()).index).toEqual(reverted.index);
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expect(await read(s, 'c.txt')).toBe('unrelated dirty\n');
  });

  it('reverts a merge with a mainline parent; refuses without one', async () => {
    const s = await open((b) =>
      b
        .branch('topic', { checkout: true })
        .commit('t', { files: { 'topic.txt': 'topic\n' } })
        .checkout('main')
        .commit('m1', { files: { 'main.txt': 'main\n' } })
        .merge('topic', { label: 'merge' }),
    );
    const merge = s.repo.oid('merge') as never;
    expectErr(await s.services.history.revert(s.session, [merge]), 'InvalidArgument');
    await roundTrip(s, () => s.services.history.revert(s.session, [merge], { mainline: 1 }), {
      afterRun: () => {
        expect(existsSync(s.abs('topic.txt'))).toBe(false);
      },
    });
  });
});
