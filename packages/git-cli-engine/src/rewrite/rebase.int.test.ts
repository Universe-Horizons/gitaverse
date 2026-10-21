/**
 * `RebasePort` and the sequence-editor bridge on real git: plain, onto/range, root,
 * rebase-merges, autostash, update-refs, every interactive action, stops and continues across
 * calls, and a rebase whose git process was killed mid-way.
 */
import { existsSync } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRefName,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Oid,
  type RepositoryInfo,
} from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';

import { conflictScenarios } from './__fixtures__/conflict-scenarios.js';
import {
  gitText,
  infoOf,
  rewriteIntStack,
  unwrap,
  type RewriteIntStack,
} from './__fixtures__/int-stack.js';
import type { RebaseTodo, SequenceOutcome } from './types.js';

let env: IsolatedGitEnv;
let stack: RewriteIntStack;
const repos: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await rewriteIntStack(env);
});

afterAll(async () => {
  await stack.engine.dispose();
  for (const r of repos) await r.dispose();
  await env.dispose();
});

async function build(
  recipe: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
): Promise<{ repo: Repo; info: RepositoryInfo }> {
  const repo = await recipe(RepoFixture.in(env)).build();
  repos.push(repo);
  return { repo, info: infoOf(repo, `rebase-${String(repos.length)}`) };
}

/** main: base, m1; feature (checked out): base, c1, c2, c3. */
const topic = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('base', { files: { 'base.txt': 'base\n' } })
    .branch('feature', { checkout: true })
    .commit('c1', { files: { 'f1.txt': '1\n' }, message: 'c1 subject' })
    .commit('c2', { files: { 'f2.txt': '2\n' }, message: 'c2 subject' })
    .commit('c3', { files: { 'f3.txt': '3\n' }, message: 'c3 subject' })
    .checkout('main')
    .commit('m1', { files: { 'm.txt': 'm\n' } })
    .checkout('feature');

const rev = unsafeRevspec;
const oid = (repo: Repo, label: string): Oid => unsafeOid(repo.oid(label));

async function subjects(repo: Repo, range = 'HEAD'): Promise<string[]> {
  const out = await gitText(repo, ['log', '--format=%s', range]);
  return out === '' ? [] : out.split('\n');
}

function bridgeDir(repo: Repo): string {
  return join(repo.gitDir, 'git-averse', 'rebase-bridge');
}

function expectStatus(out: SequenceOutcome, status: SequenceOutcome['status']): void {
  expect(out.status, JSON.stringify(out)).toBe(status);
}

describe('plain rebase', () => {
  it('replays the branch onto its upstream', async () => {
    const { repo, info } = await build(topic);
    const out = unwrap(await stack.engine.rebase.start(info, { upstream: rev('main') }));
    expectStatus(out, 'completed');
    expect(out.head).toBe(await gitText(repo, ['rev-parse', 'feature']));
    expect(await subjects(repo, 'main..feature')).toEqual([
      'c3 subject',
      'c2 subject',
      'c1 subject',
    ]);
    expect(await gitText(repo, ['merge-base', 'main', 'feature'])).toBe(repo.oid('m1'));
    expect(await gitText(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/feature');
  });

  it('reports up to date', async () => {
    const { repo, info } = await build(topic);
    const out = unwrap(await stack.engine.rebase.start(info, { upstream: rev(repo.oid('base')) }));
    expect(out).toEqual({ status: 'upToDate', head: repo.oid('c3') });
  });

  it('replays only a range onto a target, checking out the range end', async () => {
    const { repo, info } = await build((b) => topic(b).checkout('main'));
    const out = unwrap(
      await stack.engine.rebase.start(info, {
        upstream: rev('main'),
        range: { from: rev(repo.oid('c1')), to: unsafeRefName('refs/heads/feature') },
      }),
    );
    expectStatus(out, 'completed');
    expect(await gitText(repo, ['symbolic-ref', 'HEAD'])).toBe('refs/heads/feature');
    expect(await subjects(repo, 'main..feature')).toEqual(['c3 subject', 'c2 subject']);
  });

  it('onto moves the upstream..HEAD commits to another base', async () => {
    const { repo, info } = await build(topic);
    const out = unwrap(
      await stack.engine.rebase.start(info, { upstream: rev(repo.oid('c2')), onto: rev('main') }),
    );
    expectStatus(out, 'completed');
    expect(await subjects(repo, 'main..feature')).toEqual(['c3 subject']);
  });

  it('keeps merges with rebaseMerges', async () => {
    const { repo, info } = await build((b) =>
      topic(b)
        .branch('side', { at: 'c1', checkout: true })
        .commit('s1', { files: { 's.txt': 's\n' } })
        .checkout('feature')
        .merge('side', { noFf: true, label: 'mf' }),
    );
    const out = unwrap(
      await stack.engine.rebase.start(info, { upstream: rev('main'), rebaseMerges: true }),
    );
    expectStatus(out, 'completed');
    expect(await gitText(repo, ['rev-list', '--merges', '--count', 'main..feature'])).toBe('1');
    const cousins = unwrap(
      await stack.engine.rebase.start(info, {
        upstream: rev(repo.oid('base')),
        rebaseMerges: 'rebase-cousins',
      }),
    );
    expect(['completed', 'upToDate']).toContain(cousins.status);
  });

  it('autostash restores local changes; without it a dirty tree is refused', async () => {
    const { repo, info } = await build(topic);
    await writeFile(join(repo.path, 'f1.txt'), 'dirty\n');
    const before = await repo.state();
    const refused = await stack.engine.rebase.start(info, {
      upstream: rev('main'),
      autostash: false,
    });
    expect(refused.ok ? 'ok' : refused.error.code).toBe('UnstagedChanges');
    expect(await repo.state()).toEqual(before);
    const out = unwrap(
      await stack.engine.rebase.start(info, { upstream: rev('main'), autostash: true }),
    );
    expect(out).toMatchObject({ status: 'completed', autostash: 'applied' });
    expect(await readFile(join(repo.path, 'f1.txt'), 'utf8')).toBe('dirty\n');
  });

  it('updateRefs moves branches that point into the rebased commits', async () => {
    const { repo, info } = await build((b) => topic(b).branch('part', { at: 'c2' }));
    const out = unwrap(
      await stack.engine.rebase.start(info, { upstream: rev('main'), updateRefs: true }),
    );
    expectStatus(out, 'completed');
    expect(await gitText(repo, ['rev-parse', 'part'])).toBe(
      await gitText(repo, ['rev-parse', 'feature~1']),
    );
    expect(await gitText(repo, ['merge-base', 'main', 'part'])).toBe(repo.oid('m1'));
  });

  it('refuses invalid option sets before running git', async () => {
    const { info } = await build(topic);
    const cases = [
      {},
      { root: true, upstream: rev('main') },
      { root: true, range: { from: rev('main') } },
      { range: { from: rev('main') } },
      { upstream: rev('main'), range: { from: rev('main'), to: unsafeRefName('refs/tags/x') } },
      { upstream: '-x' as never },
    ];
    for (const opts of cases) {
      const r = await stack.engine.rebase.start(info, opts);
      expect(r.ok ? 'ok' : r.error.code, JSON.stringify(opts)).toBe('InvalidArgument');
    }
  });

  it('reports an unknown upstream', async () => {
    const { info } = await build(topic);
    const r = await stack.engine.rebase.start(info, { upstream: rev('nope') });
    expect(r.ok ? 'ok' : r.error.code).toBe('UnknownRevision');
  });
});

describe('interactive rebase through the bridge', () => {
  it('reorders, drops, rewords, squashes and fixes up exactly as the todo says', async () => {
    const { repo, info } = await build((b) =>
      topic(b)
        .commit('c4', { files: { 'f4.txt': '4\n' }, message: 'c4 subject' })
        .commit('c5', { files: { 'f5.txt': '5\n' }, message: 'c5 subject\n\nc5 body' }),
    );
    const todo: RebaseTodo = [
      { action: 'pick', oid: oid(repo, 'c3'), subject: 'c3 subject' },
      {
        action: 'reword',
        oid: oid(repo, 'c1'),
        message: 'c1 reworded\n\n#123 keeps this line\n; and this one\n',
      },
      { action: 'drop', oid: oid(repo, 'c2') },
      { action: 'pick', oid: oid(repo, 'c4') },
      { action: 'squash', oid: oid(repo, 'c5'), message: 'c4+c5 squashed\r\n\r\n# hash body\r\n' },
    ];
    const out = unwrap(
      await stack.engine.rebase.start(info, { upstream: rev('main'), interactive: todo }),
    );
    expectStatus(out, 'completed');
    expect(await subjects(repo, 'main..feature')).toEqual([
      'c4+c5 squashed',
      'c1 reworded',
      'c3 subject',
    ]);
    expect(await gitText(repo, ['log', '-1', '--format=%B', 'feature~1'])).toBe(
      'c1 reworded\n\n#123 keeps this line\n; and this one',
    );
    expect(await gitText(repo, ['log', '-1', '--format=%B', 'feature'])).toBe(
      'c4+c5 squashed\n\n# hash body',
    );
    expect(await gitText(repo, ['ls-tree', '--name-only', 'feature'])).toBe(
      'base.txt\nf1.txt\nf3.txt\nf4.txt\nf5.txt\nm.txt',
    );
    expect(existsSync(bridgeDir(repo))).toBe(false);
  });

  it('fixup discards, fixup -C keeps and fixup with a message replaces', async () => {
    const { repo, info } = await build(topic);
    const run = async (todo: RebaseTodo): Promise<string> => {
      await repo.git(['reset', '-q', '--hard', repo.oid('c3')]);
      expectStatus(
        unwrap(await stack.engine.rebase.start(info, { upstream: rev('main'), interactive: todo })),
        'completed',
      );
      return gitText(repo, ['log', '--format=%B', 'main..feature']);
    };
    expect(
      await run([
        { action: 'pick', oid: oid(repo, 'c1') },
        { action: 'fixup', oid: oid(repo, 'c2') },
      ]),
    ).toBe('c1 subject');
    expect(
      await run([
        { action: 'pick', oid: oid(repo, 'c1') },
        { action: 'fixup', oid: oid(repo, 'c2'), fixupMessage: 'use' },
      ]),
    ).toBe('c2 subject');
    expect(
      await run([
        { action: 'pick', oid: oid(repo, 'c1') },
        { action: 'fixup', oid: oid(repo, 'c2') },
        { action: 'fixup', oid: oid(repo, 'c3'), message: 'all three' },
      ]),
    ).toBe('all three');
  });

  it('stops at edit, reports where, and continues with the amended commit', async () => {
    const { repo, info } = await build(topic);
    const out = unwrap(
      await stack.engine.rebase.start(info, {
        upstream: rev('main'),
        interactive: [
          { action: 'pick', oid: oid(repo, 'c1') },
          { action: 'edit', oid: oid(repo, 'c2') },
          { action: 'reword', oid: oid(repo, 'c3'), message: 'c3 after edit' },
        ],
      }),
    );
    expect(out).toMatchObject({ status: 'stopped', reason: 'edit', conflicts: [] });
    const state = unwrap(await stack.engine.sequencer.state(info));
    expect(state.stoppedAt).toBe(repo.oid('c2'));
    expect(state.remaining).toBe(1);
    expect(existsSync(bridgeDir(repo))).toBe(true);
    await writeFile(join(repo.path, 'f2.txt'), 'amended\n');
    await repo.git(['commit', '-q', '-a', '--amend', '--no-edit']);
    const done = unwrap(await stack.engine.sequencer.continue(info));
    expectStatus(done, 'completed');
    // The reword registered at start is still supplied by the bridge after the stop.
    expect(await subjects(repo, 'main..feature')).toEqual([
      'c3 after edit',
      'c2 subject',
      'c1 subject',
    ]);
    expect(await gitText(repo, ['show', 'feature~1:f2.txt'])).toBe('amended');
    expect(existsSync(bridgeDir(repo))).toBe(false);
  });

  it('stops at break and at a failed exec; continue finishes', async () => {
    const { repo, info } = await build(topic);
    const out = unwrap(
      await stack.engine.rebase.start(info, {
        upstream: rev('main'),
        interactive: [
          { action: 'pick', oid: oid(repo, 'c1') },
          { action: 'break' },
          { action: 'exec', command: 'test -f f1.txt' },
          { action: 'exec', command: 'exit 3' },
          { action: 'pick', oid: oid(repo, 'c2') },
        ],
      }),
    );
    expect(out).toMatchObject({ status: 'stopped', reason: 'break' });
    const next = unwrap(await stack.engine.sequencer.continue(info));
    expect(next).toMatchObject({ status: 'stopped', reason: 'exec' });
    const done = unwrap(await stack.engine.sequencer.continue(info));
    expectStatus(done, 'completed');
    expect(await subjects(repo, 'main..feature')).toEqual(['c2 subject', 'c1 subject']);
  });

  it('a reword that conflicts gets its message after the conflict is resolved', async () => {
    const { repo, info } = await build((b) => conflictScenarios.content(b).checkout('theirs'));
    const theirs = unsafeOid(await gitText(repo, ['rev-parse', 'theirs']));
    const out = unwrap(
      await stack.engine.rebase.start(info, {
        upstream: rev('main'),
        interactive: [{ action: 'reword', oid: theirs, message: 'reworded after conflict' }],
      }),
    );
    expect(out).toMatchObject({ status: 'stopped', reason: 'conflicts' });
    const refused = await stack.engine.sequencer.continue(info);
    expect(refused.ok ? 'ok' : refused.error.code).toBe('Conflict');
    unwrap(
      await stack.engine.conflicts.takeSide(info, [unsafeRepoRelativePath('f.txt')], 'theirs'),
    );
    expectStatus(unwrap(await stack.engine.sequencer.continue(info)), 'completed');
    expect(await gitText(repo, ['log', '-1', '--format=%B'])).toBe('reworded after conflict');
    expect(existsSync(bridgeDir(repo))).toBe(false);
  });

  it('recreates merges from a rebase-merges todo with labels', async () => {
    const { repo, info } = await build((b) =>
      topic(b)
        .branch('side', { at: 'c1', checkout: true })
        .commit('s1', { files: { 's.txt': 's\n' } })
        .checkout('feature')
        .merge('side', { noFf: true, label: 'mf' })
        .commit('after', { files: { 'z.txt': 'z\n' }, message: 'after merge' }),
    );
    const out = unwrap(
      await stack.engine.rebase.start(info, {
        upstream: rev('main'),
        rebaseMerges: true,
        interactive: [
          { action: 'label', label: 'onto' },
          { action: 'reset', label: 'onto' },
          { action: 'pick', oid: oid(repo, 'c1') },
          { action: 'label', label: 'at-c1' },
          { action: 'pick', oid: oid(repo, 's1') },
          { action: 'label', label: 'side-tip' },
          { action: 'reset', label: 'at-c1' },
          { action: 'pick', oid: oid(repo, 'c2') },
          { action: 'pick', oid: oid(repo, 'c3') },
          {
            action: 'merge',
            heads: ['side-tip'],
            original: oid(repo, 'mf'),
            message: 'Merge side, reworded',
          },
          { action: 'pick', oid: oid(repo, 'after') },
          { action: 'update-ref', ref: unsafeRefName('refs/heads/side') },
        ],
      }),
    );
    expectStatus(out, 'completed');
    expect(await gitText(repo, ['log', '-1', '--format=%s', 'feature~1'])).toBe(
      'Merge side, reworded',
    );
    expect(await gitText(repo, ['rev-list', '--merges', '--count', 'main..feature'])).toBe('1');
  });

  it('rewords the root commit with root', async () => {
    const { repo, info } = await build(topic);
    const out = unwrap(
      await stack.engine.rebase.start(info, {
        root: true,
        interactive: [
          { action: 'reword', oid: oid(repo, 'base'), message: 'new root' },
          { action: 'pick', oid: oid(repo, 'c1') },
        ],
      }),
    );
    expectStatus(out, 'completed');
    expect(await subjects(repo)).toEqual(['c1 subject', 'new root']);
  });

  it('refuses an invalid todo without writing the bridge', async () => {
    const { repo, info } = await build(topic);
    const bad: RebaseTodo[] = [
      [],
      [{ action: 'squash', oid: oid(repo, 'c1') }],
      [{ action: 'reword', oid: oid(repo, 'c1') }],
      [{ action: 'pick', oid: oid(repo, 'c1'), message: 'x' }],
      [{ action: 'exec', command: 'echo a\necho b' }],
      [{ action: 'label', label: 'has space' }],
      [{ action: 'pick', oid: 'abc' as Oid }],
    ];
    for (const todo of bad) {
      const r = await stack.engine.rebase.start(info, { upstream: rev('main'), interactive: todo });
      expect(r.ok ? 'ok' : r.error.code, JSON.stringify(todo)).toBe('InvalidArgument');
      expect(existsSync(bridgeDir(repo))).toBe(false);
    }
  });

  it('git rejecting the todo leaves no rebase and no bridge behind', async () => {
    const { repo, info } = await build(topic);
    const r = await stack.engine.rebase.start(info, {
      upstream: rev('main'),
      interactive: [{ action: 'pick', oid: unsafeOid('0'.repeat(40)) }],
    });
    expect(r.ok).toBe(false);
    expect(unwrap(await stack.engine.sequencer.state(info)).operation).toEqual({ kind: 'none' });
    expect(existsSync(bridgeDir(repo))).toBe(false);
  });

  it('does not start an interactive rebase over an operation in progress', async () => {
    const { repo, info } = await build((b) => conflictScenarios.content(b));
    await repo.git(['merge', 'theirs'], { expectFail: true });
    const r = await stack.engine.rebase.start(info, {
      upstream: rev('theirs'),
      interactive: [{ action: 'pick', oid: unsafeOid(repo.oid('ours')) }],
    });
    expect(r.ok ? 'ok' : r.error.code).toBe('OperationInProgress');
    expect(existsSync(bridgeDir(repo))).toBe(false);
  });
});

describe('interrupted rebase (git killed mid-way)', () => {
  async function killMidway(): Promise<{ repo: Repo; info: RepositoryInfo; head: string }> {
    const { repo, info } = await build(topic);
    const head = await gitText(repo, ['rev-parse', 'HEAD']);
    const out = await stack.engine.rebase.start(info, {
      upstream: rev('main'),
      interactive: [
        { action: 'pick', oid: oid(repo, 'c1') },
        // The exec's shell is a child of `git rebase`: this kills git itself.
        { action: 'exec', command: 'kill -9 $PPID' },
        { action: 'reword', oid: oid(repo, 'c2'), message: 'c2 reworded after crash' },
        { action: 'pick', oid: oid(repo, 'c3') },
      ],
    });
    // Whatever git managed to say, the rebase is left in progress.
    if (out.ok) expect(out.value.status).toBe('stopped');
    return { repo, info, head };
  }

  it('is detected as a rebase in progress', async () => {
    const { info, repo } = await killMidway();
    const state = unwrap(await stack.engine.sequencer.state(info));
    expect(state.operation).toMatchObject({ kind: 'rebase', interactive: true });
    expect(state.conflicts).toEqual([]);
    expect(state.remaining).toBe(2);
    expect(existsSync(join(repo.gitDir, 'rebase-merge'))).toBe(true);
  });

  it('can be continued (the bridge still supplies messages) or aborted', async () => {
    const first = await killMidway();
    expectStatus(unwrap(await stack.engine.sequencer.continue(first.info)), 'completed');
    expect(await subjects(first.repo, 'main..feature')).toEqual([
      'c3 subject',
      'c2 reworded after crash',
      'c1 subject',
    ]);
    expect(existsSync(bridgeDir(first.repo))).toBe(false);

    const second = await killMidway();
    unwrap(await stack.engine.sequencer.abort(second.info));
    expect(await gitText(second.repo, ['rev-parse', 'HEAD'])).toBe(second.head);
    expect(unwrap(await stack.engine.sequencer.state(second.info)).operation).toEqual({
      kind: 'none',
    });
    expect(existsSync(bridgeDir(second.repo))).toBe(false);
  });
});
