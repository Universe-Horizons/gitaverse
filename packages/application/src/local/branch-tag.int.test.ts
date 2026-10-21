/**
 * Branch and tag commands on real repositories, each with undo/redo against `observableState`:
 * create/delete/rename (upstreams follow), checkout under every local-changes policy, tags
 * lightweight and annotated, rename and move.
 */
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { openLocalStack, type LocalStack } from '@git-averse/application-testing';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  withExternalGit,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';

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

async function open() {
  const s = await openLocalStack(
    RepoFixture.in(env)
      .commit('a', { files: { 'README.md': 'hello\n', 'shared.txt': 'base\n' } })
      .branch('feature', { checkout: true })
      .commit('f', { files: { 'feature.txt': 'feature\n', 'shared.txt': 'feature side\n' } })
      .checkout('main')
      .commit('b', { files: { 'main.txt': 'main\n' } }),
  );
  stacks.push(s);
  return s;
}

async function addOrigin(s: LocalStack): Promise<void> {
  await s.repo.git(['update-ref', 'refs/remotes/origin/main', 'HEAD']);
  await s.repo.git(['config', 'remote.origin.url', 'https://example.invalid/r.git']);
  await s.repo.git(['config', 'remote.origin.fetch', '+refs/heads/*:refs/remotes/origin/*']);
}

const git = async (s: LocalStack, args: string[]) =>
  new TextDecoder().decode((await s.repo.git(args)).stdout).trim();
const read = (s: LocalStack, rel: string) => readFile(join(s.repo.path, rel), 'utf8');
const write = (s: LocalStack, rel: string, text: string) => writeFile(join(s.repo.path, rel), text);

describe('branches', () => {
  it('creates a branch; undo deletes it, redo re-creates it at the same commit', async () => {
    const s = await open();
    const { value } = await roundTrip(s, () =>
      s.services.branch.create(s.session, 'topic/one', { startPoint: 'feature' }),
    );
    expect(value).toMatchObject({ ref: 'refs/heads/topic/one', oid: s.repo.oid('f') });
    expectErr(await s.services.branch.create(s.session, 'topic/one'), 'PreconditionFailed');
    expectErr(await s.services.branch.create(s.session, 'bad..name'), 'InvalidArgument');
  });

  it('force-moves an existing branch; undo moves it back', async () => {
    const s = await open();
    await roundTrip(s, () =>
      s.services.branch.create(s.session, 'feature', { startPoint: 'main', force: true }),
    );
  });

  it('creates a tracking branch; undo removes its upstream config too', async () => {
    const s = await open();
    await s.repo.git(['update-ref', 'refs/remotes/origin/feature', s.repo.oid('f')]);
    await s.repo.git(['config', 'remote.origin.url', 'https://example.invalid/r.git']);
    await s.repo.git(['config', 'remote.origin.fetch', '+refs/heads/*:refs/remotes/origin/*']);
    const { value } = await roundTrip(s, () =>
      s.services.branch.create(s.session, 'tracked', { startPoint: 'origin/feature', track: true }),
    );
    expect(value.upstream).toBe('refs/remotes/origin/feature');
    expectOk(await s.undo());
    expect(
      (await s.repo.git(['config', '--get', 'branch.tracked.merge'], { expectFail: true })).code,
    ).not.toBe(0);
  });

  it('deletes several branches; undo re-creates them with their upstream', async () => {
    const s = await open();
    await s.repo.git(['branch', 'other', 'feature']);
    await addOrigin(s);
    await s.repo.git(['branch', '--set-upstream-to=origin/main', 'other']);
    await roundTrip(
      s,
      () => s.services.branch.delete(s.session, ['feature', 'other'], { force: true }),
      {
        afterUndo: async () => {
          expect(await git(s, ['config', '--get', 'branch.other.merge'])).toBe('refs/heads/main');
        },
      },
    );
    expectErr(await s.services.branch.delete(s.session, ['main']), 'PreconditionFailed');
    expectErr(await s.services.branch.delete(s.session, ['nope']), 'NotFound');
  });

  it('refuses to delete an unmerged branch without force', async () => {
    const s = await open();
    expectErr(await s.services.branch.delete(s.session, ['feature']), 'PreconditionFailed');
  });

  it('a failing bulk delete puts back the branches it already deleted', async () => {
    const s = await open();
    await addOrigin(s);
    await s.repo.git(['branch', '--track', 'merged', 'origin/main']);
    const before = await git(s, [
      'for-each-ref',
      '--format=%(refname) %(objectname)',
      'refs/heads',
      'refs/remotes',
    ]);
    // `merged` goes first and succeeds; the unmerged `feature` then fails without force.
    expectErr(
      await s.services.branch.delete(s.session, ['merged', 'feature']),
      'PreconditionFailed',
    );
    expect(
      await git(s, [
        'for-each-ref',
        '--format=%(refname) %(objectname)',
        'refs/heads',
        'refs/remotes',
      ]),
    ).toBe(before);
    expect(await git(s, ['config', '--get', 'branch.merged.merge'])).toBe('refs/heads/main');
  });

  it('deletes a remote-tracking branch locally; undo restores it', async () => {
    const s = await open();
    await s.repo.git(['update-ref', 'refs/remotes/origin/gone', 'HEAD']);
    await roundTrip(s, () =>
      s.services.branch.delete(s.session, ['origin/gone'], { remote: true }),
    );
  });

  it('renames the checked-out branch (HEAD follows); undo renames back', async () => {
    const s = await open();
    const { after } = await roundTrip(s, () =>
      s.services.branch.rename(s.session, 'main', 'trunk'),
    );
    expect(after.head.ref).toBe('refs/heads/trunk');
    expectErr(await s.services.branch.rename(s.session, 'trunk', 'feature'), 'PreconditionFailed');
    expectErr(await s.services.branch.rename(s.session, 'main', 'other'), 'NotFound');
    expectErr(await s.services.branch.rename(s.session, 'trunk', 'trunk'), 'InvalidArgument');
  });

  it('renames over an existing branch with force; undo restores both', async () => {
    const s = await open();
    await roundTrip(s, () =>
      s.services.branch.rename(s.session, 'feature', 'main-copy', { force: false }),
    );
    await s.repo.git(['branch', 'victim', 'HEAD']);
    await roundTrip(s, () =>
      s.services.branch.rename(s.session, 'main-copy', 'victim', { force: true }),
    );
  });

  it('sets and unsets the upstream; undo restores the previous one', async () => {
    const s = await open();
    await addOrigin(s);
    const merge = async () =>
      (await s.repo.git(['config', '--get', 'branch.main.merge'], { expectFail: true })).code;
    await roundTrip(s, () => s.services.branch.setUpstream(s.session, 'main', 'origin/main'), {
      changes: false,
      afterRun: async () => {
        expect(await merge()).toBe(0);
      },
      afterUndo: async () => {
        expect(await merge()).not.toBe(0);
      },
    });
    expectOk(await s.services.branch.setUpstream(s.session, 'main', 'origin/main'));
    await roundTrip(s, () => s.services.branch.setUpstream(s.session, 'main', null), {
      changes: false,
      afterUndo: async () => {
        expect(await git(s, ['config', '--get', 'branch.main.merge'])).toBe('refs/heads/main');
      },
    });
    expectErr(await s.services.branch.setUpstream(s.session, 'main', 'origin/none'), 'NotFound');
  });

  it('undo refuses (UndoConflict) after the branch moved behind our back', async () => {
    const s = await open();
    expectOk(await s.services.branch.create(s.session, 'moving'));
    await withExternalGit(s.repo, (g) => g(['branch', '-f', 'moving', 'feature']));
    expectErr(await s.undo(), 'UndoConflict');
    expect(await git(s, ['rev-parse', 'moving'])).toBe(s.repo.oid('f'));
  });
});

describe('checkout', () => {
  it('switches branches on a clean tree; undo switches back', async () => {
    const s = await open();
    const { after } = await roundTrip(s, () =>
      s.services.branch.checkout(s.session, 'feature', { policy: 'refuse' }),
    );
    expect(after.head.ref).toBe('refs/heads/feature');
  });

  it('refuses with local changes under `refuse`, journaling nothing', async () => {
    const s = await open();
    await write(s, 'README.md', 'dirty\n');
    expectErr(
      await s.services.branch.checkout(s.session, 'feature', { policy: 'refuse' }),
      'UnstagedChanges',
    );
    expect(s.journal.entries(s.session)).toHaveLength(0);
    expect(await read(s, 'README.md')).toBe('dirty\n');
  });

  it('carries local changes over with `autostash`; undo brings them back to the old branch', async () => {
    const s = await open();
    await write(s, 'README.md', 'dirty\n');
    await roundTrip(
      s,
      () => s.services.branch.checkout(s.session, 'feature', { policy: 'autostash' }),
      {
        afterRun: async () => {
          expect(await read(s, 'README.md')).toBe('dirty\n');
          expect(await read(s, 'feature.txt')).toBe('feature\n');
          expect(await git(s, ['stash', 'list'])).toBe('');
        },
        afterUndo: async () => {
          expect(await read(s, 'README.md')).toBe('dirty\n');
        },
      },
    );
  });

  it('keeps the autostash when it conflicts with the new branch', async () => {
    const s = await open();
    await write(s, 'shared.txt', 'local edit\n');
    const r = expectOk(
      await s.services.branch.checkout(s.session, 'feature', { policy: 'autostash' }),
    );
    expect(r.value.stashLeft).toMatch(/^[0-9a-f]{40}$/);
    expect(await git(s, ['stash', 'list'])).not.toBe('');
    // The conflicted index cannot be recorded: the command succeeds without an undo entry.
    expect(r.warnings.map((w) => w.code)).toContain('undo.unavailable');
    expectErr(await s.undo(), 'NotFound');
  });

  it('discards local changes with `force`; undo restores them', async () => {
    const s = await open();
    await write(s, 'shared.txt', 'local edit\n');
    await write(s, 'untracked.txt', 'keep me\n');
    await roundTrip(
      s,
      () => s.services.branch.checkout(s.session, 'feature', { policy: 'force' }),
      {
        afterRun: async () => {
          expect(await read(s, 'shared.txt')).toBe('feature side\n');
        },
        afterUndo: async () => {
          expect(await read(s, 'shared.txt')).toBe('local edit\n');
          expect(await read(s, 'untracked.txt')).toBe('keep me\n');
        },
      },
    );
  });

  it('creates and checks out a branch, or detaches; undo removes the branch', async () => {
    const s = await open();
    const { after } = await roundTrip(s, () =>
      s.services.branch.checkout(s.session, s.repo.oid('a'), {
        policy: 'refuse',
        createBranch: 'from-a',
      }),
    );
    expect(after.refs['refs/heads/from-a']).toBe(s.repo.oid('a'));
    expectOk(await s.undo());
    expect((await s.state()).refs['refs/heads/from-a']).toBeUndefined();
    const { after: detached } = await roundTrip(s, () =>
      s.services.branch.checkout(s.session, 'feature', { policy: 'refuse', detach: true }),
    );
    expect(detached.head).toEqual({ kind: 'detached', oid: s.repo.oid('f') });
  });

  it('returns from a detached HEAD on undo', async () => {
    const s = await open();
    await s.repo.git(['checkout', '-q', '--detach', s.repo.oid('a')]);
    await roundTrip(s, () => s.services.branch.checkout(s.session, 'main', { policy: 'refuse' }));
  });

  it('refuses an unknown target', async () => {
    const s = await open();
    expectErr(
      await s.services.branch.checkout(s.session, 'no-such-branch', { policy: 'refuse' }),
      'UnknownRevision',
    );
  });
});

describe('tags', () => {
  it('creates lightweight and annotated tags; undo deletes them', async () => {
    const s = await open();
    await roundTrip(s, () => s.services.tag.create(s.session, 'v1'));
    await roundTrip(s, () =>
      s.services.tag.create(s.session, 'v2', { message: 'Release 2\n\nNotes.', target: 'feature' }),
    );
    expect(await git(s, ['cat-file', '-t', 'v2'])).toBe('tag');
    expectErr(await s.services.tag.create(s.session, 'v1'), 'PreconditionFailed');
  });

  it('deletes tags; undo brings them back (annotated objects included)', async () => {
    const s = await open();
    await s.repo.git(['tag', 'light']);
    await s.repo.git(['tag', '-a', '-m', 'annotated', 'heavy', 'feature']);
    await roundTrip(s, () => s.services.tag.delete(s.session, ['light', 'heavy']));
    expectErr(await s.services.tag.delete(s.session, 'missing'), 'NotFound');
  });

  it('renames in one command (create + delete); annotations are kept', async () => {
    const s = await open();
    await s.repo.git(['tag', '-a', '-m', 'Release notes', 'old-name']);
    const journaled = s.journal.entries(s.session).length;
    const { value } = await roundTrip(
      s,
      () => s.services.tag.rename(s.session, 'old-name', 'new-name'),
      {
        afterRun: async () => {
          expect(await git(s, ['tag', '-l', '--format=%(contents:subject)', 'new-name'])).toBe(
            'Release notes',
          );
          expect(await git(s, ['tag', '-l', 'old-name'])).toBe('');
        },
      },
    );
    expect(value.ref).toBe('refs/tags/new-name');
    expect(s.journal.entries(s.session).length).toBe(journaled + 1);
    await s.repo.git(['tag', 'light']);
    await roundTrip(s, () => s.services.tag.rename(s.session, 'light', 'light2'));
    expectErr(await s.services.tag.rename(s.session, 'light2', 'new-name'), 'PreconditionFailed');
  });

  it('moves lightweight and annotated tags; undo moves them back', async () => {
    const s = await open();
    await s.repo.git(['tag', 'light', s.repo.oid('a')]);
    await s.repo.git(['tag', '-a', '-m', 'moving release', 'heavy', s.repo.oid('a')]);
    await roundTrip(s, () => s.services.tag.move(s.session, 'light', 'feature'));
    await roundTrip(s, () => s.services.tag.move(s.session, 'heavy', 'feature'), {
      afterRun: async () => {
        expect(await git(s, ['rev-parse', 'heavy^{commit}'])).toBe(s.repo.oid('f'));
        expect(await git(s, ['tag', '-l', '--format=%(contents:subject)', 'heavy'])).toBe(
          'moving release',
        );
      },
    });
  });
});
