/**
 * Integration tests on the real machine: the global git config sync through the real git CLI
 * engine in a temporary HOME, external tool launches through a real process spawner running a
 * recording node script, and editor detection on a real directory tree.
 */
import { chmod, mkdir, mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir, homedir } from 'node:os';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  nodeFileSystem,
  realClock,
  realGitEngineFactory,
  type RealGitEngineFactory,
} from '@git-averse/application-testing';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { AppError } from '@git-averse/kernel';
import { FakeEnv, InMemoryDocumentStore, RecordingLogger } from '@git-averse/testing';

import { FakeTabs, errorCode, value } from './__fixtures__/harness.js';
import { NodeTestSpawner } from './__fixtures__/node-spawner.js';
import { EditorDetector } from './editor-detector.js';
import { ExternalToolsService } from './external-tools-service.js';
import { globalGitConfigFromPort } from './global-git-config.js';
import { SpawnerExternalLauncher } from './launcher.js';
import { ProfileService } from './profile-service.js';
import { SettingsService } from './settings-service.js';

let env: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});
afterEach(async () => {
  for (const c of cleanup.splice(0).reverse()) await c();
});

async function realHomeGitConfigState(): Promise<string> {
  const path = join(homedir(), '.gitconfig');
  try {
    const s = await stat(path);
    return `${String(s.mtimeMs)}:${String(s.size)}`;
  } catch {
    return 'absent';
  }
}

describe('global git config sync through the real git engine', () => {
  async function stack() {
    const repo: Repo = await RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build();
    const engines: RealGitEngineFactory = await realGitEngineFactory(repo);
    cleanup.push(() => engines.dispose());
    const discovered = await engines.discover(repo.path);
    const info = value(discovered);
    const engine = engines.engine();
    const store = new InMemoryDocumentStore();
    const logger = new RecordingLogger();
    const settings = new SettingsService({
      store,
      clock: realClock,
      logger,
      platform: process.platform === 'win32' ? 'win32' : 'linux',
    });
    await settings.load();
    const tabs = new FakeTabs([{ repoPath: '/tmp/a', order: 0 }]);
    const profiles = new ProfileService({
      store,
      clock: realClock,
      logger,
      tabs,
      settings,
      gitConfig: globalGitConfigFromPort(engine.config, info),
    });
    await profiles.load();
    const global = async (key: string): Promise<string | null> => {
      const r = await repo.git(['config', '--global', '--get', key], { expectFail: true });
      return r.code === 0 ? new TextDecoder().decode(r.stdout).replace(/\n$/, '') : null;
    };
    return { repo, profiles, tabs, global, store };
  }

  it('writes user.* to the temporary HOME only, and never to the developer config', async () => {
    const before = await realHomeGitConfigState();
    const t = await stack();
    value(
      await t.profiles.create({
        name: 'Work',
        identity: {
          name: 'Ada Lovelace',
          email: 'ada@work.example',
          signingKey: 'ABCDEF0123456789',
        },
        gitconfigSync: true,
      }),
    );
    value(await t.profiles.switch('work'));
    expect(await t.global('user.name')).toBe('Ada Lovelace');
    expect(await t.global('user.email')).toBe('ada@work.example');
    expect(await t.global('user.signingkey')).toBe('ABCDEF0123456789');
    const file = await readFile(
      env.env['GIT_CONFIG_GLOBAL'] ?? join(env.home, '.gitconfig'),
      'utf8',
    );
    expect(file).toContain('Ada Lovelace');
    expect(await realHomeGitConfigState()).toBe(before);
  });

  it('switching to a profile without a signing key removes it; switching back restores', async () => {
    const t = await stack();
    value(
      await t.profiles.create({
        name: 'A',
        identity: { name: 'A', email: 'a@x.org', signingKey: 'KEYA' },
        gitconfigSync: true,
      }),
    );
    value(
      await t.profiles.create({
        name: 'B',
        identity: { name: 'B', email: 'b@x.org' },
        gitconfigSync: true,
      }),
    );
    value(await t.profiles.switch('a'));
    expect(await t.global('user.signingkey')).toBe('KEYA');
    value(await t.profiles.switch('b'));
    expect(await t.global('user.name')).toBe('B');
    expect(await t.global('user.signingkey')).toBeNull();
    value(await t.profiles.switch('a'));
    expect(await t.global('user.signingkey')).toBe('KEYA');
  });

  it('round-trips awkward values through real git', async () => {
    const t = await stack();
    const names = [
      'Zoë "Z" O\'Neil',
      'Ünï Çödé 日本語',
      '  spaced  ',
      'back\\slash',
      'hash # not comment ; semi',
      '-leading-dash',
      'a=b',
      '$(touch pwned)',
    ];
    for (const [i, name] of names.entries()) {
      value(
        await t.profiles.create({
          name: `P${String(i)}`,
          identity: { name, email: `p${String(i)}@x.org` },
          gitconfigSync: true,
        }),
      );
      value(await t.profiles.switch(`p${String(i)}`));
      expect(await t.global('user.name')).toBe(name);
    }
  });

  it('rolls the real config back when the tabs cannot be restored', async () => {
    const t = await stack();
    await t.repo.git(['config', '--global', 'user.name', 'Original']);
    await t.repo.git(['config', '--global', 'user.email', 'orig@x.org']);
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'Ada', email: 'ada@work.example', signingKey: 'K' },
        gitconfigSync: true,
      }),
    );
    t.tabs.failSet = AppError.create({
      code: 'Io',
      message: { key: 'x', fallback: 'tabs failed' },
    });
    expect(errorCode(await t.profiles.switch('work'))).toBe('Io');
    expect(await t.global('user.name')).toBe('Original');
    expect(await t.global('user.email')).toBe('orig@x.org');
    expect(await t.global('user.signingkey')).toBeNull();
    expect(t.profiles.active()?.id).toBe('default');
  });

  it('commits made after a sync carry the synced identity', async () => {
    const t = await stack();
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'Sync Author', email: 'sync@work.example' },
        gitconfigSync: true,
      }),
    );
    value(await t.profiles.switch('work'));
    await writeFile(join(t.repo.path, 'b.txt'), 'b\n');
    await t.repo.git(['add', 'b.txt']);
    await t.repo.git(['commit', '-m', 'with synced identity']);
    const log = await t.repo.git(['log', '-1', '--format=%an <%ae>']);
    expect(new TextDecoder().decode(log.stdout).trim()).toBe('Sync Author <sync@work.example>');
  });
});

describe('launching external tools through a real process', () => {
  let dir: string;
  let script: string;
  beforeAll(async () => {
    dir = await mkdtemp(join(tmpdir(), 'ga-launch-'));
    script = join(dir, 'record.mjs');
    await writeFile(
      script,
      `import { writeFileSync } from 'node:fs';
const [out, mode, ...rest] = process.argv.slice(2);
if (mode === 'hang') { setInterval(() => {}, 1000); }
else {
  writeFileSync(out, JSON.stringify({ args: rest, cwd: process.cwd(), home: process.env.HOME ?? null, hasStdin: !process.stdin.isTTY }));
  process.exit(mode.startsWith('exit=') ? Number(mode.slice(5)) : 0);
}
`,
    );
  });
  afterAll(async () => {
    await rm(dir, { recursive: true, force: true });
  });

  async function tools() {
    const h = await makeSettings();
    const spawner = new NodeTestSpawner();
    const fakeEnv = new FakeEnv({
      platform: process.platform === 'win32' ? 'win32' : 'linux',
      vars: env.env,
    });
    const launcher = new SpawnerExternalLauncher(spawner, fakeEnv);
    const service = new ExternalToolsService({
      settings: h,
      launcher,
      env: fakeEnv,
      fs: nodeFileSystem,
    });
    return { settings: h, service, spawner };
  }

  const template = (out: string, mode: string, ...rest: string[]) =>
    `"${process.execPath}" "${script}" "${out}" ${mode} ${rest.join(' ')}`;

  it('runs the command template with exact arguments, the repo as cwd and no shell expansion', async () => {
    const t = await tools();
    const out = join(dir, 'out1.json');
    await t.settings.set('tools.editor', {
      preset: 'custom',
      template: template(out, 'ok', '"{file}"', '--line={line}', '"{repo}"'),
    });
    const nasty = join(
      dir,
      'a b',
      `x"y'; touch ${join(dir, 'pwned')} $(touch ${join(dir, 'pwned2')}) \`id\` *.txt`,
    );
    await mkdir(join(dir, 'a b'), { recursive: true });
    const repoDir = join(dir, 'repo with space');
    await mkdir(repoDir, { recursive: true });
    const launched = value(
      await t.service.launch('editor', { file: nasty, line: 42, repo: repoDir }),
    );
    expect(await launched.exit).toEqual({ code: 0, signal: null });
    const recorded = JSON.parse(await readFile(out, 'utf8')) as {
      args: string[];
      cwd: string;
      hasStdin: boolean;
    };
    expect(recorded.args).toEqual([nasty, '--line=42', repoDir]);
    expect(await realpathOrSame(recorded.cwd)).toBe(await realpathOrSame(repoDir));
    await expect(stat(join(dir, 'pwned'))).rejects.toThrow();
    await expect(stat(join(dir, 'pwned2'))).rejects.toThrow();
  });

  it('the child gets the isolated environment, not the developer HOME', async () => {
    const t = await tools();
    const out = join(dir, 'out2.json');
    await t.settings.set('tools.terminal', {
      preset: 'custom',
      template: template(out, 'ok', '"{repo}"'),
    });
    const launched = value(await t.service.launch('terminal', { repo: dir }));
    await launched.exit;
    const recorded = JSON.parse(await readFile(out, 'utf8')) as { home: string };
    expect(recorded.home).toBe(env.home);
  });

  it('reports the exit code of a merge tool', async () => {
    const t = await tools();
    const out = join(dir, 'out3.json');
    await t.settings.set('tools.merge', {
      preset: 'custom',
      template: template(out, 'exit=3', '"{local}"', '"{remote}"', '"{base}"', '"{merged}"'),
    });
    const r = value(
      await t.service.launch('merge', { local: '/l', remote: '/r', base: '/b', merged: '/m' }),
    );
    expect(await r.exit).toEqual({ code: 3, signal: null });
    expect((JSON.parse(await readFile(out, 'utf8')) as { args: string[] }).args).toEqual([
      '/l',
      '/r',
      '/b',
      '/m',
    ]);
  });

  it('a missing program is NotFound', async () => {
    const t = await tools();
    await t.settings.set('tools.diff', {
      preset: 'custom',
      template: '/definitely/not/installed/tool "{local}" "{remote}"',
    });
    expect(errorCode(await t.service.launch('diff', { local: '/l', remote: '/r' }))).toBe(
      'NotFound',
    );
  });

  it('aborting the signal terminates a running tool', async () => {
    const t = await tools();
    await t.settings.set('tools.editor', {
      preset: 'custom',
      template: template(join(dir, 'unused.json'), 'hang'),
    });
    const c = new AbortController();
    const r = value(await t.service.launch('editor', { file: '/x' }, { signal: c.signal }));
    c.abort();
    const exit = await r.exit;
    expect(exit.signal).toBe('SIGKILL');
  });

  it('refuses unsafe paths before spawning anything', async () => {
    const t = await tools();
    await t.settings.set('tools.editor', {
      preset: 'custom',
      template: template(join(dir, 'unused.json'), 'ok', '{file}'),
    });
    expect(errorCode(await t.service.launch('editor', { file: '--inspect=0.0.0.0' }))).toBe(
      'InvalidArgument',
    );
    expect(errorCode(await t.service.launch('editor', { file: 'a\nb' }))).toBe('InvalidArgument');
    expect(t.spawner.specs).toEqual([]);
  });
});

describe('editor detection on a real directory tree', () => {
  it.skipIf(process.platform === 'win32')(
    'finds executables on PATH and ignores non-files',
    async () => {
      const dir = await mkdtemp(join(tmpdir(), 'ga-editors-'));
      cleanup.push(() => rm(dir, { recursive: true, force: true }));
      const bin1 = join(dir, 'bin1');
      const bin2 = join(dir, 'bin2');
      await mkdir(bin1);
      await mkdir(bin2);
      await writeFile(join(bin1, 'code'), '#!/bin/sh\n');
      await chmod(join(bin1, 'code'), 0o755);
      await writeFile(join(bin2, 'subl'), '#!/bin/sh\n');
      await mkdir(join(bin2, 'zed'));
      const detector = new EditorDetector({
        fs: nodeFileSystem,
        env: new FakeEnv({
          platform: 'linux',
          homeDir: dir,
          vars: { PATH: `${bin1}:${bin2}:${join(dir, 'missing')}` },
        }),
      });
      const r = value(await detector.detect());
      expect(r.map((e) => [e.id, e.executable])).toEqual([
        ['vscode', join(bin1, 'code')],
        ['sublime', join(bin2, 'subl')],
      ]);
    },
  );
});

async function makeSettings(): Promise<SettingsService> {
  const s = new SettingsService({
    store: new InMemoryDocumentStore(),
    clock: realClock,
    logger: new RecordingLogger(),
    platform: process.platform === 'win32' ? 'win32' : 'linux',
  });
  await s.load();
  return s;
}

async function realpathOrSame(p: string): Promise<string> {
  const { realpath } = await import('node:fs/promises');
  try {
    return await realpath(p);
  } catch {
    return p;
  }
}
