/**
 * Live recall check of the classifier against the git under test (the golden corpus is
 * recorded from git 2.43; this suite re-produces the most important cases on whatever git the
 * matrix runs, so wording changes in newer versions are caught).
 */
import { chmod, mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { unsafeRefName, unsafeRevspec } from '@git-averse/domain';
import {
  makeIsolatedGitEnv,
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import type { ErrorCode } from '@git-averse/kernel';

import { infoOf, intStack, type IntStack } from '../__fixtures__/int-stack.js';
import { GitCommandBuilder } from '../command/builder.js';
import type { GitCommand } from '../command/git-command.js';

let env: IsolatedGitEnv;
let stack: IntStack;
let repo: Repo;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
  repo = await RepoFixture.in(env)
    .commit('base', { files: { 'f.txt': 'base\n' } })
    .branch('topic', { checkout: true })
    .commit('t', { files: { 'f.txt': 'topic\n' } })
    .checkout('main')
    .commit('m', { files: { 'f.txt': 'main\n' } })
    .remote('origin')
    .build();
});
afterAll(async () => {
  await repo.dispose();
  await env.dispose();
});

const git = (r: Repo = repo): GitCommandBuilder =>
  GitCommandBuilder.for(infoOf(r), stack.installation);

async function codeOf(cmd: GitCommand): Promise<ErrorCode | 'ok'> {
  const r = await stack.executor.run(cmd);
  return r.ok ? 'ok' : r.error.code;
}

describe('classification of live git failures', () => {
  it('maps branch, ref and revision failures', async () => {
    expect(await codeOf(git().sub('branch').arg('topic').build())).toBe('PreconditionFailed');
    expect(await codeOf(git().sub('branch').flag('-d').arg('topic').build())).toBe(
      'PreconditionFailed',
    );
    expect(await codeOf(git().sub('branch').flag('-d').arg('nope').build())).toBe('NotFound');
    expect(
      await codeOf(
        git().sub('rev-parse').flag('--verify').rev(unsafeRevspec('nope')).readOnly().build(),
      ),
    ).toBe('UnknownRevision');
    const wrongOld = repo.oid('base');
    expect(
      await codeOf(
        git()
          .sub('update-ref')
          .ref(unsafeRefName('refs/heads/main'))
          .arg(repo.oid('t'))
          .arg(wrongOld)
          .build(),
      ),
    ).toBe('PreconditionFailed');
    expect(await codeOf(git().sub('rev-parse').arg('topic@{u}').readOnly().build())).toBe(
      'PreconditionFailed',
    );
    expect(await codeOf(git().sub('stash pop').build())).toBe('NotFound');
  });

  it('maps merge conflicts, refusal to overwrite and unrelated histories', async () => {
    const r = await RepoFixture.in(env)
      .commit('base', { files: { 'f.txt': 'base\n' } })
      .branch('topic', { checkout: true })
      .commit('t', { files: { 'f.txt': 'topic\n' } })
      .checkout('main')
      .commit('m', { files: { 'f.txt': 'main\n' } })
      .orphan('lonely')
      .commit('l', { files: { 'l.txt': 'l\n' } })
      .checkout('main')
      .build();
    try {
      await r.writeFile('f.txt', 'dirty\n');
      expect(await codeOf(git(r).sub('checkout').arg('topic').build())).toBe('WouldOverwrite');
      await r.git(['checkout', '--', 'f.txt']);
      expect(await codeOf(git(r).sub('merge').flag('--no-edit').arg('lonely').build())).toBe(
        'UnrelatedHistories',
      );
      expect(await codeOf(git(r).sub('merge').flag('--ff-only').arg('topic').build())).toBe(
        'NonFastForward',
      );
      expect(await codeOf(git(r).sub('merge').flag('--no-edit').arg('topic').build())).toBe(
        'Conflict',
      );
      expect(await codeOf(git(r).sub('commit').opt('-m', 'x').build())).toBe('Conflict');
    } finally {
      await r.dispose();
    }
  });

  it('maps push rejections against a local bare remote', async () => {
    await repo.git(['push', '-q', 'origin', 'main']);
    await repo.git(['update-ref', 'refs/heads/main', repo.oid('base')]);
    expect(await codeOf(git().sub('push').arg('origin').arg('main').build())).toBe(
      'NonFastForward',
    );
    const remote = repo.remotes['origin'] ?? '';
    const hook = await RepoFixture.in(env)
      .commit('x', { files: { 'x.txt': 'x\n' } })
      .build();
    try {
      await hook.git(['remote', 'add', 'origin', remote]);
      // A pre-receive hook in the bare remote declines every push.
      await mkdir(join(remote, 'hooks'), { recursive: true });
      await writeFile(
        join(remote, 'hooks', 'pre-receive'),
        '#!/bin/sh\necho "policy: no"\nexit 1\n',
      );
      await chmod(join(remote, 'hooks', 'pre-receive'), 0o755);
      expect(
        await codeOf(git(hook).sub('push').arg('origin').arg('HEAD:refs/heads/other').build()),
      ).toBe('HookRejected');
    } finally {
      await hook.dispose();
    }
  });

  it('maps detached and unborn states', async () => {
    const r = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .detach()
      .build();
    try {
      expect(await codeOf(git(r).sub('symbolic-ref').arg('HEAD').readOnly().build())).toBe(
        'DetachedHead',
      );
    } finally {
      await r.dispose();
    }
    const empty = await RepoFixture.in(env).build();
    try {
      expect(await codeOf(git(empty).sub('log').readOnly().build())).toBe('PreconditionFailed');
    } finally {
      await empty.dispose();
    }
  });
});
