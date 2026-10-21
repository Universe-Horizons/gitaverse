import { readFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { unsafeRevspec } from '@git-averse/domain';
import {
  makeIsolatedGitEnv,
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { secret } from '@git-averse/kernel';
import { eventually } from '@git-averse/testing';

import { dec, unwrap, unwrapErr } from '../__fixtures__/helpers.js';
import { infoOf, intStack, type IntStack } from '../__fixtures__/int-stack.js';
import { GitCommandBuilder } from '../command/builder.js';

let env: IsolatedGitEnv;
let stack: IntStack;
let repo: Repo;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env, { GIT_DIR: '/nonexistent/evil/.git', GIT_WORK_TREE: '/nonexistent' });
  repo = await RepoFixture.in(env)
    .commit('a', {
      files: { 'README.md': 'hello\n', 'dïr/ファイル name.txt': 'unicode\n', '-rf': 'dash\n' },
    })
    .commit('b', { files: { 'README.md': 'hello world\n' } })
    .build();
});
afterAll(async () => {
  await repo.dispose();
  await env.dispose();
});

const git = (r: Repo = repo): GitCommandBuilder =>
  GitCommandBuilder.for(infoOf(r), stack.installation);

function isAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

describe('GitExecutor with real git', () => {
  it('runs hardened commands; inherited GIT_DIR/GIT_WORK_TREE are ignored; quotepath is off', async () => {
    await repo.writeFile('dïr/ファイル name.txt', 'changed\n');
    const out = unwrap(
      await stack.executor.run(
        git().sub('status').flag('--porcelain=v2').flag('-z').readOnly().build(),
      ),
    );
    const text = dec(out.stdout);
    expect(text).toContain('dïr/ファイル name.txt');
    expect(text).not.toContain('\\');
    await repo.git(['checkout', '--', '.']);
  });

  it('places revisions after --end-of-options and pathspecs after --, also for "-rf"', async () => {
    const out = unwrap(
      await stack.executor.run(
        git()
          .sub('log')
          .opt('--format', '%s')
          .rev(unsafeRevspec('HEAD'))
          .pathspecs([{ path: '-rf' }])
          .readOnly()
          .build(),
      ),
    );
    expect(dec(out.stdout).trim()).toBe('a');
    const glob = unwrap(
      await stack.executor.run(
        git()
          .sub('ls-files')
          .pathspecs([{ path: '*.md', magic: 'glob' }])
          .readOnly()
          .build(),
      ),
    );
    expect(dec(glob.stdout).trim()).toBe('README.md');
    const literal = unwrap(
      await stack.executor.run(
        git()
          .sub('ls-files')
          .pathspecs([{ path: '*.md' }])
          .readOnly()
          .build(),
      ),
    );
    expect(dec(literal.stdout)).toBe('');
  });

  it('the subcommands that accept --end-of-options run with it', async () => {
    const head = unsafeRevspec('HEAD');
    const cases: GitCommandBuilder[] = [
      git().sub('rev-parse').flag('--verify').rev(head),
      git().sub('show').flag('-s').rev(head),
      git().sub('rev-list').rev(head),
      git().sub('cat-file').flag('-t').rev(head),
      git().sub('merge-base').rev(head).rev(unsafeRevspec('HEAD~1')),
      git().sub('diff').flag('--stat').rev(unsafeRevspec('HEAD~1')).rev(head),
      git().sub('ls-tree').rev(head),
      git().sub('for-each-ref').arg('refs/heads'),
      git().sub('name-rev').rev(head),
      git().sub('describe').flag('--always').rev(head),
      git().sub('config').flag('--get').arg('core.bare'),
      git().sub('diff-tree').flag('-r').rev(head),
      git().sub('stash list'),
    ];
    for (const b of cases) {
      const r = await stack.executor.run(b.readOnly().build());
      expect(r.ok, b.build().args.join(' ')).toBe(true);
    }
    const checkout = await stack.executor.run(git().sub('checkout').flag('-q').rev(head).build());
    expect(checkout.ok).toBe(true);
    await repo.git(['checkout', '-q', 'main']);
    // Subcommands that reject or misread the marker run without it; the builder refuses
    // dash-led positionals for them instead.
    const without: GitCommandBuilder[] = [
      git()
        .sub('archive')
        .flag('--format=tar')
        .rev(head)
        .pathspecs([{ path: 'README.md' }]),
      git()
        .sub('check-attr')
        .arg('diff')
        .pathspecs([{ path: 'README.md' }]),
      git().sub('var').arg('GIT_COMMITTER_IDENT'),
      git().sub('submodule status'),
      git()
        .sub('update-index')
        .flag('--refresh')
        .pathspecs([{ path: 'README.md' }]),
      git()
        .sub('blame')
        .flag('-p')
        .rev(head)
        .pathspecs([{ path: 'README.md' }]),
    ];
    for (const b of without) {
      const cmd = b.readOnly().build();
      expect(cmd.args).not.toContain('--end-of-options');
      const r = await stack.executor.run(cmd);
      expect(r.ok, cmd.args.join(' ')).toBe(true);
    }
  });

  it('commits with a message on stdin; a Secret on stdin never reaches argv', async () => {
    const r = await RepoFixture.in(env)
      .commit('base', { files: { 'f.txt': '1\n' } })
      .build();
    try {
      await r.writeFile('f.txt', '2\n');
      unwrap(
        await stack.executor.run(
          git(r)
            .sub('add')
            .pathspecs([{ path: 'f.txt' }])
            .build(),
        ),
      );
      const msg = secret('token-in-commit-message-xyz');
      const cmd = git(r)
        .sub('commit')
        .flag('-q')
        .opt('-F', '-')
        .stdin(`subject\n\nbody ${msg}\n`)
        .env({
          GIT_AUTHOR_DATE: '2024-01-01T00:00:00+0000',
          GIT_COMMITTER_DATE: '2024-01-01T00:00:00+0000',
        })
        .build();
      expect(cmd.args.join(' ')).not.toContain(msg);
      unwrap(await stack.executor.run(cmd));
      const log = await r.git(['log', '-1', '--format=%B']);
      expect(dec(log.stdout)).toContain(msg);
    } finally {
      await r.dispose();
    }
  });

  it('adds thousands of pathspecs through --pathspec-from-file', async () => {
    const files: Record<string, string> = {};
    for (let i = 0; i < 1500; i++)
      files[`many/file with space ${String(i).padStart(4, '0')}.txt`] = `${i}\n`;
    const r = await RepoFixture.in(env)
      .commit('base', { files: { 'x.txt': 'x\n' } })
      .files(files)
      .build();
    try {
      const cmd = git(r)
        .sub('add')
        .pathspecs(Object.keys(files).map((path) => ({ path })))
        .build();
      expect(cmd.args).toContain('--pathspec-from-file=-');
      unwrap(await stack.executor.run(cmd));
      const staged = await r.git(['diff', '--cached', '--name-only', '-z']);
      expect(
        dec(staged.stdout)
          .split('\0')
          .filter((x) => x !== ''),
      ).toHaveLength(1500);
    } finally {
      await r.dispose();
    }
  });

  it('classifies real failures', async () => {
    const notRepo = await stack.executor.run(
      GitCommandBuilder.for(null, stack.installation)
        .sub('status')
        .cwd(env.home)
        .readOnly()
        .build(),
    );
    expect(unwrapErr(notRepo).code).toBe('NotARepository');
    const unknown = await stack.executor.run(
      git().sub('log').rev(unsafeRevspec('no-such-branch')).readOnly().build(),
    );
    expect(unwrapErr(unknown).code).toBe('UnknownRevision');
    const nothing = await stack.executor.run(git().sub('commit').opt('-m', 'x').build());
    expect(unwrapErr(nothing).code).toBe('NothingToCommit');
    const badObject = await stack.executor.run(
      git()
        .sub('cat-file')
        .flag('-p')
        .rev(unsafeRevspec('0123456789abcdef0123456789abcdef01234567'))
        .readOnly()
        .build(),
    );
    expect(['UnknownRevision', 'NotFound']).toContain(unwrapErr(badObject).code);
    const expected = await stack.executor.run(
      git()
        .sub('merge-base')
        .flag('--is-ancestor')
        .rev(unsafeRevspec('HEAD'))
        .rev(unsafeRevspec('HEAD~1'))
        .expectExit(0, 1)
        .readOnly()
        .build(),
    );
    expect(unwrap(expected).exitCode).toBe(1);
  });

  it('IndexLocked: optional-lock reads pass, a locked read is retried once, writes fail at once', async () => {
    const r = await RepoFixture.in(env)
      .commit('base', { files: { 'f.txt': '1\n' } })
      .lock()
      .build();
    try {
      // GIT_OPTIONAL_LOCKS=0: status does not need the index lock.
      unwrap(
        await stack.executor.run(git(r).sub('status').flag('--porcelain=v2').readOnly().build()),
      );
      const before = stack.spawner.spawned.length;
      const refresh = await stack.executor.run(
        git(r).sub('update-index').flag('--refresh').readOnly().build(),
      );
      expect(unwrapErr(refresh).code).toBe('IndexLocked');
      expect(stack.spawner.spawned.length - before).toBe(2);
      const mid = stack.spawner.spawned.length;
      await r.writeFile('f.txt', '2\n');
      const add = await stack.executor.run(
        git(r)
          .sub('add')
          .pathspecs([{ path: 'f.txt' }])
          .build(),
      );
      expect(unwrapErr(add).code).toBe('IndexLocked');
      expect(stack.spawner.spawned.length - mid).toBe(1);
    } finally {
      await r.dispose();
    }
  });

  it('a timeout kills a hung git child and its hook process tree (no orphans)', async () => {
    const r = await RepoFixture.in(env)
      .commit('base', { files: { 'f.txt': '1\n' } })
      .hook('pre-commit', 'sleep 60 &\necho $! > "$(git rev-parse --git-dir)/sleeper.pid"\nwait')
      .build();
    try {
      await r.writeFile('f.txt', '2\n');
      await r.git(['add', 'f.txt']);
      const res = await stack.executor.run(
        git(r).sub('commit').opt('-m', 'hung').timeout(1500).build(),
      );
      expect(unwrapErr(res).code).toBe('Timeout');
      const pid = Number((await readFile(join(r.gitDir, 'sleeper.pid'), 'utf8')).trim());
      expect(pid).toBeGreaterThan(0);
      await eventually(() => !isAlive(pid), { timeoutMs: 5000 });
      expect(stack.scheduler.stats.running).toBe(0);
    } finally {
      await r.dispose();
    }
  });

  it('cancelling a running kill-class command kills it; queued-only commands finish', async () => {
    const ac = new AbortController();
    const hung = stack.executor.run(
      git().sub('cat-file').flag('--batch').readOnly().interactiveStdin().build(),
      { signal: ac.signal },
    );
    setTimeout(() => {
      ac.abort();
    }, 100);
    expect(unwrapErr(await hung).code).toBe('Cancelled');

    const r = await RepoFixture.in(env)
      .commit('base', { files: { 'f.txt': '1\n' } })
      .hook('pre-commit', 'sleep 1')
      .build();
    try {
      await r.writeFile('f.txt', '2\n');
      await r.git(['add', 'f.txt']);
      const ac2 = new AbortController();
      const commit = stack.executor.run(git(r).sub('commit').opt('-m', 'kept').build(), {
        signal: ac2.signal,
      });
      setTimeout(() => {
        ac2.abort();
      }, 100);
      unwrap(await commit);
      expect(dec((await r.git(['log', '-1', '--format=%s'])).stdout).trim()).toBe('kept');
    } finally {
      await r.dispose();
    }
  });

  it('streams large output with back-pressure and hook output on stderr', async () => {
    const r = await RepoFixture.in(env)
      .commit('base', { files: { 'x.txt': 'x\n' } })
      .largeFile('big.bin', 3 * 1024 * 1024 + 17)
      .build();
    try {
      await r.git(['add', 'big.bin']);
      await r.git(['commit', '-qm', 'big']);
      const s = stack.executor.stream(
        git(r).sub('cat-file').arg('blob').arg('HEAD:big.bin').readOnly().build(),
      );
      let bytes = 0;
      for await (const chunk of s.stdout) bytes += chunk.length;
      expect(bytes).toBe(3 * 1024 * 1024 + 17);
      expect(unwrap(await s.done).exitCode).toBe(0);
    } finally {
      await r.dispose();
    }
    const h = await RepoFixture.in(env)
      .commit('base', { files: { 'f.txt': '1\n' } })
      .hook('pre-commit', 'echo "lint: checking" >&2\necho "lint: ok" >&2')
      .build();
    try {
      await h.writeFile('f.txt', '2\n');
      await h.git(['add', 'f.txt']);
      const s = stack.executor.stream(git(h).sub('commit').opt('-m', 'hooked').build());
      const stderr = (async () => {
        let t = '';
        for await (const x of s.stderr) t += x;
        return t;
      })();
      for await (const chunk of s.stdout) expect(chunk.length).toBeGreaterThan(0);
      unwrap(await s.done);
      expect(await stderr).toContain('lint: ok');
    } finally {
      await h.dispose();
    }
  });
});
