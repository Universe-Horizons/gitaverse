import { mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { RepoFixture } from './builder.js';
import { makeIsolatedGitEnv } from './env.js';
import { runGit, text } from './git-runner.js';

const saved: Record<string, string | undefined> = {};
const planted = [
  'HOME',
  'XDG_CONFIG_HOME',
  'GIT_AUTHOR_NAME',
  'GIT_AUTHOR_EMAIL',
  'GIT_COMMITTER_NAME',
  'GIT_DIR',
  'GIT_CONFIG_COUNT',
  'GIT_CONFIG_KEY_0',
  'GIT_CONFIG_VALUE_0',
  'GIT_WORK_TREE',
  'GIT_INDEX_FILE',
  'GIT_CONFIG_GLOBAL',
];

beforeEach(() => {
  for (const k of planted) saved[k] = process.env[k];
});
afterEach(() => {
  for (const k of planted) {
    const v = saved[k];
    if (v === undefined) Reflect.deleteProperty(process.env, k);
    else process.env[k] = v;
  }
});

describe('makeIsolatedGitEnv', () => {
  it('ignores a planted ~/.gitconfig with user.name and core.autocrlf', async () => {
    const fakeHome = await mkdtemp(join(tmpdir(), 'fx-planted-'));
    await writeFile(
      join(fakeHome, '.gitconfig'),
      '[user]\n\tname = Planted Person\n\temail = planted@evil.example\n[core]\n\tautocrlf = true\n\tfsmonitor = true\n',
    );
    await mkdir(join(fakeHome, 'xdg', 'git'), { recursive: true });
    await writeFile(join(fakeHome, 'xdg', 'git', 'config'), '[user]\n\tname = Planted XDG\n');
    process.env['HOME'] = fakeHome;
    process.env['XDG_CONFIG_HOME'] = join(fakeHome, 'xdg');
    const env = await makeIsolatedGitEnv();
    try {
      expect(env.home).not.toBe(fakeHome);
      const get = async (key: string): Promise<string> =>
        text(await runGit(env.git, ['config', '--get', key], { env: env.env, cwd: env.home }));
      expect(await get('user.name')).toBe('Fixture User');
      expect(await get('core.autocrlf')).toBe('false');
      const origins = text(
        await runGit(env.git, ['config', '--list', '--show-origin'], {
          env: env.env,
          cwd: env.home,
        }),
      );
      expect(origins).not.toContain('Planted');
      expect(origins).not.toContain(fakeHome);
      for (const line of origins.split('\n'))
        expect(line.startsWith(`file:${join(env.home, '.gitconfig')}`), line).toBe(true);
      // And a real commit made through the fixture carries the pinned identity.
      const repo = await RepoFixture.in(env)
        .commit('a', { files: { f: '1' } })
        .build();
      expect(
        text(
          await runGit(env.git, ['log', '-1', '--format=%an <%ae>'], {
            cwd: repo.path,
            env: env.env,
          }),
        ),
      ).toBe('Fixture User <fixture@example.com>');
    } finally {
      await env.dispose();
    }
  });

  it('ignores GIT_* variables of the parent process', async () => {
    process.env['GIT_AUTHOR_NAME'] = 'Parent Author';
    process.env['GIT_AUTHOR_EMAIL'] = 'parent@example.com';
    process.env['GIT_COMMITTER_NAME'] = 'Parent Committer';
    process.env['GIT_DIR'] = '/nonexistent/dir';
    process.env['GIT_WORK_TREE'] = '/nonexistent/tree';
    process.env['GIT_INDEX_FILE'] = '/nonexistent/index';
    process.env['GIT_CONFIG_COUNT'] = '1';
    process.env['GIT_CONFIG_KEY_0'] = 'user.name';
    process.env['GIT_CONFIG_VALUE_0'] = 'Injected';
    process.env['GIT_CONFIG_GLOBAL'] = '/nonexistent/config';
    const env = await makeIsolatedGitEnv();
    try {
      expect(
        Object.keys(env.env).filter((k) => k.startsWith('GIT_') && k !== 'GIT_CONFIG_GLOBAL'),
      ).not.toContain('GIT_DIR');
      for (const k of [
        'GIT_AUTHOR_NAME',
        'GIT_AUTHOR_EMAIL',
        'GIT_COMMITTER_NAME',
        'GIT_DIR',
        'GIT_WORK_TREE',
        'GIT_INDEX_FILE',
        'GIT_CONFIG_COUNT',
        'GIT_CONFIG_KEY_0',
        'GIT_CONFIG_VALUE_0',
      ]) {
        expect(env.env).not.toHaveProperty(k);
      }
      expect(env.env['GIT_CONFIG_GLOBAL']).toBe(join(env.home, '.gitconfig'));
      const repo = await RepoFixture.in(env)
        .commit('a', { files: { f: '1' } })
        .build();
      expect(
        text(
          await runGit(env.git, ['log', '-1', '--format=%an|%cn'], {
            cwd: repo.path,
            env: env.env,
          }),
        ),
      ).toBe('Fixture User|Fixture User');
      expect(repo.gitDir).toBe(join(repo.path, '.git'));
    } finally {
      await env.dispose();
    }
  });

  it('honours autocrlf and extraConfig', async () => {
    const env = await makeIsolatedGitEnv({
      autocrlf: true,
      extraConfig: { 'user.name': 'Custom', 'core.abbrev': '12', 'url.https://x/.insteadOf': 'x:' },
    });
    try {
      const get = async (key: string): Promise<string> =>
        text(await runGit(env.git, ['config', '--get', key], { env: env.env, cwd: env.home }));
      expect(await get('core.autocrlf')).toBe('true');
      expect(await get('user.name')).toBe('Custom');
      expect(await get('core.abbrev')).toBe('12');
      expect(await readFile(join(env.home, '.gitconfig'), 'utf8')).toContain('insteadOf');
    } finally {
      await env.dispose();
    }
  });

  it('autocrlf = true really converts a checkout, and false does not', async () => {
    const eol = async (autocrlf: boolean): Promise<string> => {
      const env = await makeIsolatedGitEnv({ autocrlf });
      try {
        const repo = await RepoFixture.in(env)
          .commit('a', { files: { 'f.txt': 'a\nb\n' } })
          .build();
        await repo.git(['rm', '--cached', '-q', 'f.txt']);
        await repo.deleteFile('f.txt');
        await repo.git(['reset', '--hard', '-q']);
        return (await readFile(join(repo.path, 'f.txt'))).toString('latin1');
      } finally {
        await env.dispose();
      }
    };
    expect(await eol(false)).toBe('a\nb\n');
    expect(await eol(true)).toBe('a\r\nb\r\n');
  });

  it('rejects an invalid extraConfig key and a missing git binary, leaving nothing behind', async () => {
    // A private temp directory (os.tmpdir() reads TMPDIR / TEMP / TMP) shows what was left behind.
    const privateTmp = await mkdtemp(join(tmpdir(), 'fx-private-tmp-'));
    const savedTmp = {
      TMPDIR: process.env['TMPDIR'],
      TEMP: process.env['TEMP'],
      TMP: process.env['TMP'],
    };
    for (const k of ['TMPDIR', 'TEMP', 'TMP']) process.env[k] = privateTmp;
    try {
      await expect(makeIsolatedGitEnv({ extraConfig: { nodot: 'x' } })).rejects.toThrow(
        /invalid extraConfig/,
      );
      await expect(makeIsolatedGitEnv({ extraConfig: { '--file': 'x' } })).rejects.toThrow(
        /invalid extraConfig/,
      );
      await expect(makeIsolatedGitEnv({ git: '/nonexistent/git' })).rejects.toThrow();
      expect(await readdir(privateTmp)).toEqual([]);
    } finally {
      for (const [k, v] of Object.entries(savedTmp)) {
        if (v === undefined) Reflect.deleteProperty(process.env, k);
        else process.env[k] = v;
      }
      await rm(privateTmp, { recursive: true, force: true });
    }
  });

  it('accepts an explicit git binary', async () => {
    const env = await makeIsolatedGitEnv({ git: 'git' });
    expect(env.git).toBe('git');
    await env.dispose();
  });

  it('git defaults from GIT_AVERSE_TEST_GIT', async () => {
    const before = process.env['GIT_AVERSE_TEST_GIT'];
    process.env['GIT_AVERSE_TEST_GIT'] = 'git';
    try {
      const env = await makeIsolatedGitEnv();
      expect(env.git).toBe('git');
      await env.dispose();
    } finally {
      if (before === undefined) Reflect.deleteProperty(process.env, 'GIT_AVERSE_TEST_GIT');
      else process.env['GIT_AVERSE_TEST_GIT'] = before;
    }
  });

  it('nextDate is environment-wide, monotonic and independent of builds', async () => {
    const env = await makeIsolatedGitEnv();
    try {
      const first = env.nextDate();
      await RepoFixture.in(env)
        .commit('a', { files: { f: '1' } })
        .build();
      const second = env.nextDate();
      expect(first).toBe('2024-01-01T00:00:00+0000');
      expect(second).toBe('2024-01-01T00:01:00+0000');
      // git accepts the format.
      const r = await runGit(env.git, ['-c', 'x.y=z', 'var', 'GIT_COMMITTER_IDENT'], {
        env: { ...env.env, GIT_COMMITTER_DATE: first },
      });
      expect(text(r)).toContain('1704067200 +0000');
    } finally {
      await env.dispose();
    }
  });

  it('dispose removes home and repositories, and is idempotent', async () => {
    const env = await makeIsolatedGitEnv();
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { f: '1' } })
      .build();
    await env.dispose();
    await expect(stat(env.home)).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(stat(repo.path)).rejects.toMatchObject({ code: 'ENOENT' });
    await expect(env.dispose()).resolves.toBeUndefined();
  });

  it('GIT_AVERSE_TEST_KEEP_TMP=1 keeps the temporary directories', async () => {
    const before = process.env['GIT_AVERSE_TEST_KEEP_TMP'];
    process.env['GIT_AVERSE_TEST_KEEP_TMP'] = '1';
    try {
      const env = await makeIsolatedGitEnv();
      const repo = await RepoFixture.in(env)
        .commit('a', { files: { f: '1' } })
        .build();
      await repo.dispose();
      await env.dispose();
      await expect(stat(env.home)).resolves.toBeDefined();
      await expect(stat(repo.path)).resolves.toBeDefined();
      Reflect.deleteProperty(process.env, 'GIT_AVERSE_TEST_KEEP_TMP');
      const { removeWithRetry } = await import('./fs-utils.js');
      await removeWithRetry(join(env.home, '..'));
    } finally {
      if (before === undefined) Reflect.deleteProperty(process.env, 'GIT_AVERSE_TEST_KEEP_TMP');
      else process.env['GIT_AVERSE_TEST_KEEP_TMP'] = before;
    }
  });

  it('two environments are fully separate', async () => {
    const [a, b] = await Promise.all([makeIsolatedGitEnv(), makeIsolatedGitEnv()]);
    try {
      expect(a.home).not.toBe(b.home);
      await RepoFixture.in(a, { name: 'same' })
        .commit('a', { files: { f: '1' } })
        .build();
      await RepoFixture.in(b, { name: 'same' })
        .commit('a', { files: { f: '1' } })
        .build();
    } finally {
      await Promise.all([a.dispose(), b.dispose()]);
    }
  });
});
