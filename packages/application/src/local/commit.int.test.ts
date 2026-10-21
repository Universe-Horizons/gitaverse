/**
 * Commit commands on real repositories: co-author trailers, amend (published warning), reword,
 * hooks that decline, templates, the first commit; each with undo/redo against
 * `observableState`.
 */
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
  const base = RepoFixture.in(env).commit('a', {
    files: { 'README.md': 'hello\n', 'b.txt': 'b\n' },
  });
  const s = await openLocalStack(build === undefined ? base : build(base));
  stacks.push(s);
  return s;
}

async function messageOf(s: LocalStack, rev = 'HEAD'): Promise<string> {
  return new TextDecoder().decode((await s.repo.git(['log', '-1', '--format=%B', rev])).stdout);
}

async function stageFile(s: LocalStack, rel: string, text: string): Promise<void> {
  await writeFile(join(s.repo.path, rel), text);
  await s.repo.git(['add', '--', rel]);
}

describe('commit', () => {
  it('commits with co-author trailers; undo moves the branch back, keeping the staged change', async () => {
    const s = await open();
    await stageFile(s, 'README.md', 'v2\n');
    const { value, before } = await roundTrip(s, () =>
      s.services.commit.commit(s.session, {
        message: 'Change readme\n\nBody text.',
        coAuthors: [
          { name: 'Ada Lovelace', email: 'ada@example.com' },
          { name: 'Dup', email: 'ADA@example.com' },
          { name: 'Grace Hopper', email: 'grace@example.com' },
        ],
      }),
    );
    expect(value).toMatch(/^[0-9a-f]{40}$/);
    expect(await messageOf(s)).toBe(
      'Change readme\n\nBody text.\n\nCo-authored-by: Ada Lovelace <ada@example.com>\nCo-authored-by: Grace Hopper <grace@example.com>\n\n',
    );
    expectOk(await s.undo());
    expect((await s.state()).index).toEqual(before.index);
  });

  it('makes the first commit of an unborn branch; undo makes it unborn again', async () => {
    const s = await openLocalStack(RepoFixture.in(env).files({ 'first.txt': 'x\n' }));
    stacks.push(s);
    await s.repo.git(['add', 'first.txt']);
    const { before } = await roundTrip(s, () =>
      s.services.commit.commit(s.session, { message: 'Initial' }),
    );
    expect(before.head.kind).toBe('unborn');
  });

  it('reports NothingToCommit and journals nothing', async () => {
    const s = await open();
    expectErr(await s.services.commit.commit(s.session, { message: 'nothing' }), 'NothingToCommit');
    expect(s.journal.entries(s.session)).toHaveLength(0);
    expectOk(await s.services.commit.commit(s.session, { message: 'empty', allowEmpty: true }));
  });

  it('amends; a published commit gets a warning, undo restores the old commit', async () => {
    const s = await open();
    await s.repo.git(['update-ref', 'refs/remotes/origin/main', 'HEAD']);
    await stageFile(s, 'b.txt', 'amended\n');
    const r = expectOk(
      await s.services.commit.commit(s.session, { message: 'a, amended', amend: true }),
    );
    expect(r.warnings.map((w) => w.code)).toEqual(['commit.amendPublished']);
    expectOk(await s.undo());
    expect(await messageOf(s)).toBe('a\n\n');
    expectOk(await s.redo());
    expect(await messageOf(s)).toBe('a, amended\n\n');
  });

  it('amends an unpublished commit without warnings', async () => {
    const s = await open((b) => b.commit('local', { files: { 'c.txt': 'c\n' } }));
    await s.repo.git(['update-ref', 'refs/remotes/origin/main', s.repo.oid('a')]);
    const r = expectOk(
      await s.services.commit.commit(s.session, {
        message: 'local, amended',
        amend: true,
        allowEmpty: true,
      }),
    );
    expect(r.warnings).toEqual([]);
  });

  it('rewords HEAD keeping its tree and the staged changes', async () => {
    const s = await open();
    await stageFile(s, 'README.md', 'staged, not part of the reword\n');
    const tree = new TextDecoder().decode((await s.repo.git(['rev-parse', 'HEAD^{tree}'])).stdout);
    await roundTrip(s, () => s.services.commit.amendMessage(s.session, 'Better subject\n\nMore.'), {
      afterRun: async () => {
        expect(await messageOf(s)).toBe('Better subject\n\nMore.\n\n');
        expect(
          new TextDecoder().decode((await s.repo.git(['rev-parse', 'HEAD^{tree}'])).stdout),
        ).toBe(tree);
        const cached = new TextDecoder().decode(
          (await s.repo.git(['diff', '--cached', '--name-only'])).stdout,
        );
        expect(cached).toBe('README.md\n');
      },
    });
  });

  it('a declining hook is HookRejected with its output; op.output carries it too', async () => {
    const s = await open((b) =>
      b.hook('pre-commit', 'echo "lint failed: no semicolons" >&2', { exit: 1 }),
    );
    await stageFile(s, 'README.md', 'v2\n');
    const outputs: string[] = [];
    s.executor.events.on('op.output', (e) => outputs.push(e.text));
    const e = expectErr(
      await s.services.commit.commit(s.session, { message: 'blocked' }),
      'HookRejected',
    );
    expect(String(e.details['hookOutput'])).toContain('lint failed: no semicolons');
    expect(outputs.join('')).toContain('lint failed');
    expect(s.journal.entries(s.session)).toHaveLength(0);
    // `noVerify` skips the hook.
    expectOk(await s.services.commit.commit(s.session, { message: 'forced', noVerify: true }));
  });

  it('reads the commit template without comment lines', async () => {
    const s = await open();
    await writeFile(
      join(s.repo.path, '.template'),
      'Subject\n\n# explain why\nWhy:\n# trailing comment\n\n',
    );
    expect(expectOk(await s.services.commit.template(s.session))).toEqual({
      text: '',
      source: 'none',
    });
    await s.repo.git(['config', 'commit.template', '.template']);
    expect(expectOk(await s.services.commit.template(s.session))).toEqual({
      text: 'Subject\n\nWhy:',
      source: 'repo',
    });
    await s.repo.git(['config', 'core.commentChar', ';']);
    expect(expectOk(await s.services.commit.template(s.session)).text).toContain('# explain why');
    await s.repo.git(['config', 'commit.template', 'missing.txt']);
    expectErr(await s.services.commit.template(s.session), 'NotFound');
    expect(await readFile(join(s.repo.path, '.template'), 'utf8')).toContain('Subject');
  });

  it('concludes a merge after its conflicts were resolved', async () => {
    const s = await open((b) => b.conflict({ path: 'conflict.txt' }));
    // Commands that would clobber the merge are blocked; staging and commit are not.
    expectErr(await s.services.history.reset(s.session, 'HEAD', 'hard'), 'OperationInProgress');
    expectErr(
      await s.services.branch.checkout(s.session, 'main', { policy: 'force' }),
      'OperationInProgress',
    );
    await writeFile(join(s.repo.path, 'conflict.txt'), 'resolved\n');
    expectOk(await s.services.staging.stage(s.session, ['conflict.txt']));
    expectOk(await s.services.commit.commit(s.session, { message: 'Merge resolved' }));
    expect(await messageOf(s)).toBe('Merge resolved\n\n');
    const parents = new TextDecoder()
      .decode((await s.repo.git(['log', '-1', '--format=%P'])).stdout)
      .trim()
      .split(' ');
    expect(parents).toHaveLength(2);
  });
});
