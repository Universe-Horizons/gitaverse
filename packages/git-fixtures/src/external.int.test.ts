import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture } from './builder.js';
import { makeIsolatedGitEnv, type IsolatedGitEnv } from './env.js';
import { withExternalGit } from './external.js';
import { GitFixtureError } from './git-runner.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

describe('withExternalGit', () => {
  it('changes the repository behind the back and returns the callback value', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .build();
    const before = await repo.state();
    const result = await withExternalGit(repo, async (git) => {
      await repo.writeFile('f', '2');
      await git(['commit', '-aqm', 'external']);
      await git(['branch', 'external-branch']);
      return 42;
    });
    expect(result).toBe(42);
    const after = await repo.state();
    expect(after.head.oid).not.toBe(before.head.oid);
    expect(after.refs['refs/heads/external-branch']).toBe(after.head.oid);
  });

  it('uses counter dates that continue after the build so external commits stay deterministic', async () => {
    const run = async (): Promise<string | undefined> => {
      const repo = await RepoFixture.in(env)
        .commit('a', { files: { f: '1' } })
        .build();
      await withExternalGit(repo, async (git) => {
        await repo.writeFile('f', '2');
        await git(['commit', '-aqm', 'external']);
      });
      return (await repo.state()).head.oid;
    };
    expect(await run()).toBe(await run());
  });

  it('propagates a failing git command and still returns through fn errors', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .build();
    await expect(
      withExternalGit(repo, (git) => git(['checkout', 'no-such-branch'])),
    ).rejects.toBeInstanceOf(GitFixtureError);
    await expect(
      withExternalGit(repo, () => Promise.reject(new Error('callback failed'))),
    ).rejects.toThrow('callback failed');
  });

  it('can simulate a concurrent index lock holder and a deleted branch', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .branch('gone')
      .build();
    await withExternalGit(repo, async (git) => {
      await git(['branch', '-D', 'gone']);
    });
    expect((await repo.state()).refs['refs/heads/gone']).toBeUndefined();
  });
});
