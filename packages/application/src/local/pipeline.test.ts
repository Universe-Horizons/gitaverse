/**
 * The local handlers inside the real command pipeline over the in-memory `FakeGit`: operation
 * state blocking, published warnings in the result, stale `index.lock`, queued cancellation,
 * and undo/redo of reset and stage restoring the observable state.
 */
import { afterEach, describe, expect, it } from 'vitest';

import { unsafeRefName, type Oid } from '@git-averse/domain';
import { ok } from '@git-averse/kernel';
import type { CommitPort } from '@git-averse/ports';
import { scriptedPort } from '@git-averse/testing';

import { FakeGit, fakeGitDir, fakeRoot } from '../commands/__fixtures__/fake-git.js';
import { makeHarness, type Harness } from '../commands/__fixtures__/harness.js';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { localHandlers } from './handlers/index.js';

const harnesses: Harness[] = [];

/** FakeGit's observable state without our own refs (the undo chain). */
function observable(fake: FakeGit) {
  const st = fake.observable();
  return {
    ...st,
    refs: Object.fromEntries(
      Object.entries(st.refs).filter(([k]) => !k.startsWith('refs/git-averse/')),
    ),
  };
}
afterEach(async () => {
  for (const h of harnesses.splice(0)) await h.dispose();
});

interface Setup {
  readonly h: Harness;
  readonly fake: FakeGit;
  readonly commit: ReturnType<typeof scriptedPort<CommitPort>>;
  readonly c1: Oid;
  readonly c2: Oid;
  published: readonly string[];
}

async function setup(): Promise<Setup> {
  const fake = new FakeGit();
  const c1 = fake.commitFiles({ 'a.txt': 'a\n', 'b.txt': 'b\n' }, 'one');
  const c2 = fake.commitFiles({ 'a.txt': 'a2\n' }, 'two');
  const commit = scriptedPort<CommitPort>('commit');
  const state: Setup = { h: undefined as never, fake, commit, c1, c2, published: [] };
  // FakeGit's engine is a plain object: add the ports it lacks for these handlers.
  const engine = fake.engine as unknown as Record<string, unknown>;
  engine['commit'] = commit;
  const log = fake.engine.log as unknown as Record<string, unknown>;
  log['isAncestor'] = (_r: unknown, a: string, b: string) =>
    Promise.resolve(ok(a === c1 && b === c2));
  log['containingRefs'] = () => Promise.resolve(ok(state.published.map((r) => unsafeRefName(r))));
  const h = await makeHarness({ fake, samples: false, handlers: localHandlers({ fs: fake.fs }) });
  harnesses.push(h);
  return Object.assign(state, { h });
}

describe('local handlers in the pipeline', () => {
  it('refuses history rewrites during a merge but lets staging and the concluding commit run', async () => {
    const s = await setup();
    s.fake.opState = { kind: 'merge', heads: [] };
    expectErr(
      await s.h.executor.run(s.h.session, {
        type: 'reset',
        params: { target: s.c1, mode: 'hard' },
      }),
      'OperationInProgress',
    );
    expectErr(
      await s.h.executor.run(s.h.session, {
        type: 'branch.checkout',
        params: { target: s.c1, policy: 'force', detach: false },
      }),
      'OperationInProgress',
    );
    await s.fake.fs.writeFileAtomic(`${fakeRoot}/a.txt`, 'resolved\n');
    expectOk(await s.h.executor.run(s.h.session, { type: 'stage', params: { paths: ['a.txt'] } }));
    s.commit.expectCall('commit').returns(ok(s.c2));
    expectOk(
      await s.h.executor.run(s.h.session, {
        type: 'commit',
        params: {
          message: 'merge',
          amend: false,
          noVerify: false,
          coAuthors: [],
          allowEmpty: false,
        },
      }),
    );
    s.fake.opState = { kind: 'rebase', interactive: false };
    expectErr(
      await s.h.executor.run(s.h.session, {
        type: 'commit',
        params: {
          message: 'during rebase',
          amend: false,
          noVerify: false,
          coAuthors: [],
          allowEmpty: false,
        },
      }),
      'OperationInProgress',
    );
  });

  it('reset of published commits succeeds with a warning; undo and redo restore the state', async () => {
    const s = await setup();
    s.published = ['refs/remotes/origin/main'];
    const before = observable(s.fake);
    const r = expectOk(
      await s.h.executor.run(s.h.session, {
        type: 'reset',
        params: { target: s.c1, mode: 'hard' },
      }),
    );
    expect(r.warnings.map((w) => w.code)).toContain('reset.dropsPublished');
    expect(r.journalEntryId).toBeDefined();
    const after = observable(s.fake);
    expect(after.head.oid).toBe(s.c1);
    expectOk(await s.h.journal.undo(s.h.session, s.h.executor));
    expect(observable(s.fake)).toEqual(before);
    expectOk(await s.h.journal.redo(s.h.session, s.h.executor));
    expect(observable(s.fake)).toEqual(after);
  });

  it('a forward reset needs no warning; soft reset undo keeps the worktree', async () => {
    const s = await setup();
    s.published = ['refs/remotes/origin/main'];
    expectOk(
      await s.h.executor.run(s.h.session, {
        type: 'reset',
        params: { target: s.c1, mode: 'soft' },
      }),
    );
    const forward = expectOk(
      await s.h.executor.run(s.h.session, {
        type: 'reset',
        params: { target: s.c2, mode: 'mixed' },
      }),
    );
    expect(forward.warnings).toEqual([]);
    expectOk(await s.h.journal.undo(s.h.session, s.h.executor));
    expectOk(await s.h.journal.undo(s.h.session, s.h.executor));
    expect(observable(s.fake).head.oid).toBe(s.c2);
  });

  it('stage undo restores the index; redo stages again', async () => {
    const s = await setup();
    await s.fake.fs.writeFileAtomic(`${fakeRoot}/b.txt`, 'changed\n');
    const before = observable(s.fake);
    expectOk(await s.h.executor.run(s.h.session, { type: 'stage', params: { paths: 'all' } }));
    const after = observable(s.fake);
    expect(after.index).not.toEqual(before.index);
    expectOk(await s.h.journal.undo(s.h.session, s.h.executor));
    expect(observable(s.fake)).toEqual(before);
    expectOk(await s.h.journal.redo(s.h.session, s.h.executor));
    expect(observable(s.fake)).toEqual(after);
  });

  it('refuses index-changing commands while index.lock exists', async () => {
    const s = await setup();
    s.fake.fs.seed({ [`${fakeGitDir}/index.lock`]: '' });
    expectErr(
      await s.h.executor.run(s.h.session, { type: 'stage', params: { paths: 'all' } }),
      'IndexLocked',
    );
    expectErr(
      await s.h.executor.run(s.h.session, {
        type: 'commit',
        params: { message: 'x', amend: false, noVerify: false, coAuthors: [], allowEmpty: false },
      }),
      'IndexLocked',
    );
    // Ref-only commands do not need the index.
    expect(
      (await s.h.executor.run(s.h.session, { type: 'tag.delete', params: { names: ['nope'] } })).ok,
    ).toBe(false);
  });

  it('a command cancelled while queued never runs', async () => {
    const s = await setup();
    const controller = new AbortController();
    controller.abort();
    expectErr(
      await s.h.executor.run(
        s.h.session,
        {
          type: 'commit',
          params: { message: 'x', amend: false, noVerify: false, coAuthors: [], allowEmpty: false },
        },
        { signal: controller.signal },
      ),
      'Cancelled',
    );
    expect(s.commit.calls).toEqual([]);
  });

  it('invalid parameters are rejected before anything runs', async () => {
    const s = await setup();
    const e = expectErr(
      await s.h.executor.run(s.h.session, { type: 'stage', params: { paths: ['../escape'] } }),
      'InvalidArgument',
    );
    expect(e.details['issues']).toBeDefined();
    expect(s.h.journal.entries(s.h.session)).toHaveLength(0);
  });
});
