/**
 * Worktrees, submodules, ignore files, hooks and init on real repositories, with undo/redo where
 * the command is undoable.
 */
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  nodeFileSystem,
  openLocalStack,
  realClock,
  realGitEngineFactory,
  type LocalStack,
} from '@git-averse/application-testing';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  removeWithRetry,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';

import { expectErr, expectOk, roundTrip } from './__fixtures__/checks.js';
import { InitService } from './init-service.js';
import { initTemplates } from './init-templates.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

async function open(
  build?: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
) {
  const base = RepoFixture.in(env)
    .commit('a', { files: { 'README.md': 'hello\n', 'src/a.ts': 'a\n' } })
    .branch('feature');
  const s = await openLocalStack(build === undefined ? base : build(base));
  cleanups.push(() => s.dispose());
  return s;
}

async function tempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), 'git-averse-local-'));
  cleanups.push(() => removeWithRetry(dir));
  return dir;
}

const text = async (s: LocalStack, args: string[]) =>
  new TextDecoder().decode((await s.repo.git(args)).stdout).trim();
const worktreePaths = async (s: LocalStack) =>
  (await text(s, ['worktree', 'list', '--porcelain']))
    .split('\n')
    .filter((l) => l.startsWith('worktree '));

describe('worktrees', () => {
  it('adds a worktree with a new branch; undo removes both, redo adds them again', async () => {
    const s = await open();
    const path = join(await tempDir(), 'wt one');
    const { value } = await roundTrip(
      s,
      () => s.services.worktree.add(s.session, { path, newBranch: 'wt-branch' }),
      {
        afterRun: async () => {
          expect(await worktreePaths(s)).toHaveLength(2);
        },
        afterUndo: async () => {
          expect(await worktreePaths(s)).toHaveLength(1);
          expect(existsSync(path)).toBe(false);
        },
      },
    );
    expect(value.createdBranch).toBe('refs/heads/wt-branch');
    const listed = expectOk(await s.services.worktree.list(s.session));
    expect(listed.map((w) => w.isMain)).toEqual([true, false]);
  });

  it('shares the pipeline with a session on the linked worktree', async () => {
    const s = await open();
    const path = join(await tempDir(), 'wt');
    expectOk(await s.services.worktree.add(s.session, { path, branch: 'feature' }));
    const wt = await s.openAt(path);
    await writeFile(join(path, 'wt.txt'), 'from the worktree\n');
    expectOk(await s.services.staging.stage(wt, ['wt.txt']));
    const committed = expectOk(await s.services.commit.commit(wt, { message: 'in worktree' }));
    expect(await text(s, ['rev-parse', 'feature'])).toBe(committed.value);
    // Each worktree has its own journal: undo in the main worktree undoes the add, not the commit.
    expect(s.journal.entries(wt).map((e) => e.type)).toEqual(['stage', 'commit']);
    expectOk(await s.journal.undo(wt, s.executor));
    expect(await text(s, ['rev-parse', 'feature'])).toBe(s.repo.oid('a'));
    expectErr(await s.services.worktree.remove(wt, path, { force: false }), 'PreconditionFailed');
  });

  it('locks and unlocks; undo restores the lock and its reason', async () => {
    const s = await open();
    const path = join(await tempDir(), 'locked');
    expectOk(await s.services.worktree.add(s.session, { path, detach: true }));
    await roundTrip(s, () => s.services.worktree.lock(s.session, path, 'on a USB disk'), {
      changes: false,
      afterRun: async () => {
        expect(
          (await text(s, ['worktree', 'list', '--porcelain'])).includes('locked on a USB disk'),
        ).toBe(true);
      },
    });
    expectErr(await s.services.worktree.lock(s.session, path), 'PreconditionFailed');
    await roundTrip(s, () => s.services.worktree.unlock(s.session, path), {
      changes: false,
      afterUndo: async () => {
        expect(await text(s, ['worktree', 'list', '--porcelain'])).toContain(
          'locked on a USB disk',
        );
      },
    });
    expectErr(await s.services.worktree.unlock(s.session, path), 'PreconditionFailed');
  });

  it('removes a worktree and its branch; undo re-adds a fresh checkout', async () => {
    const s = await open();
    const path = join(await tempDir(), 'gone');
    expectOk(await s.services.worktree.add(s.session, { path, newBranch: 'temp' }));
    await writeFile(join(path, 'dirty.txt'), 'x\n');
    expectErr(
      await s.services.worktree.remove(s.session, path, { force: false }),
      'UnstagedChanges',
    );
    await roundTrip(
      s,
      () => s.services.worktree.remove(s.session, path, { force: true, deleteBranch: true }),
      {
        afterRun: () => {
          expect(existsSync(path)).toBe(false);
        },
        afterUndo: () => {
          expect(existsSync(join(path, 'README.md'))).toBe(true);
          expect(existsSync(join(path, 'dirty.txt'))).toBe(false);
        },
      },
    );
    expectErr(
      await s.services.worktree.remove(s.session, s.repo.path, { force: true }),
      'PreconditionFailed',
    );
    expectErr(
      await s.services.worktree.remove(s.session, '/no/such/worktree', { force: true }),
      'NotFound',
    );
  });

  it('prunes missing worktrees (not undoable)', async () => {
    const s = await open();
    const path = join(await tempDir(), 'pruned');
    expectOk(await s.services.worktree.add(s.session, { path, detach: true }));
    await removeWithRetry(path);
    const r = expectOk(await s.services.worktree.prune(s.session));
    expect(r.journalEntryId).toBeUndefined();
    expect(await worktreePaths(s)).toHaveLength(1);
  });
});

describe('submodules', () => {
  it('adds, updates and removes a submodule; undo restores .gitmodules and the index', async () => {
    const lib = RepoFixture.in(env).commit('lib', { files: { 'lib.txt': 'lib\n' } });
    const libRepo = await lib.build();
    cleanups.push(() => libRepo.dispose());
    const s = await open();
    await roundTrip(
      s,
      () => s.services.submodule.add(s.session, { url: libRepo.path, path: 'vendor/lib' }),
      {
        afterRun: async () => {
          expect(await readFile(join(s.repo.path, 'vendor/lib/lib.txt'), 'utf8')).toBe('lib\n');
          expect(await readFile(join(s.repo.path, '.gitmodules'), 'utf8')).toContain('vendor/lib');
        },
        afterUndo: () => {
          expect(existsSync(join(s.repo.path, '.gitmodules'))).toBe(false);
        },
      },
    );
    const listed = expectOk(await s.services.submodule.list(s.session));
    expect(listed.map((x) => x.path)).toEqual(['vendor/lib']);
    expectOk(await s.services.commit.commit(s.session, { message: 'add lib' }));
    const update = expectOk(
      await s.services.submodule.update(s.session, { paths: ['vendor/lib'] }),
    );
    expect(update.journalEntryId).toBeUndefined();
    await roundTrip(s, () => s.services.submodule.remove(s.session, 'vendor/lib'), {
      afterRun: () => {
        expect(existsSync(join(s.repo.path, 'vendor/lib/lib.txt'))).toBe(false);
      },
      afterUndo: async () => {
        expect(await readFile(join(s.repo.path, 'vendor/lib/lib.txt'), 'utf8')).toBe('lib\n');
      },
    });
    expectErr(await s.services.submodule.remove(s.session, 'not/a/submodule'), 'NotFound');
  });

  it('initialises submodules; undo unregisters them', async () => {
    const lib = RepoFixture.in(env).commit('lib', { files: { 'lib.txt': 'lib\n' } });
    const s = await open((b) => b.submodule('lib', { from: lib }));
    await s.repo.git(['submodule', 'deinit', '-q', '-f', 'lib']);
    await s.repo.git(['config', '--remove-section', 'submodule.lib'], { expectFail: true });
    const url = async () =>
      (await s.repo.git(['config', '--get', 'submodule.lib.url'], { expectFail: true })).code;
    await roundTrip(s, () => s.services.submodule.init(s.session), {
      changes: false,
      afterRun: async () => {
        expect(await url()).toBe(0);
      },
      afterUndo: async () => {
        expect(await url()).not.toBe(0);
      },
    });
  });
});

describe('ignore', () => {
  it('adds patterns to the root, nested and exclude files, preserving lines; undo restores', async () => {
    const s = await open((b) =>
      b.commit('ig', {
        files: { '.gitignore': '# keep me\r\nnode_modules/\r\n', 'src/gen/x.js': 'x\n' },
      }),
    );
    await writeFile(join(s.repo.path, 'build.log'), 'log\n');
    await roundTrip(
      s,
      () => s.services.ignore.ignore(s.session, { pattern: '*.log', file: 'root' }),
      {
        afterRun: async () => {
          expect(await readFile(join(s.repo.path, '.gitignore'), 'utf8')).toBe(
            '# keep me\r\nnode_modules/\r\n*.log\r\n',
          );
        },
        afterUndo: async () => {
          expect(await readFile(join(s.repo.path, '.gitignore'), 'utf8')).toBe(
            '# keep me\r\nnode_modules/\r\n',
          );
        },
        changes: false,
      },
    );
    const nested = await roundTrip(
      s,
      () => s.services.ignore.ignore(s.session, { pattern: 'src/gen/*.map', file: 'nested' }),
      {
        changes: false,
        afterUndo: () => {
          expect(existsSync(join(s.repo.path, 'src/gen/.gitignore'))).toBe(false);
        },
      },
    );
    expect(nested.value).toMatchObject({
      file: 'src/gen/.gitignore',
      line: '/*.map',
      previous: null,
    });
    await roundTrip(
      s,
      () => s.services.ignore.ignore(s.session, { pattern: 'secret.txt', file: 'exclude' }),
      {
        changes: false,
        afterRun: async () => {
          expect(await readFile(join(s.repo.gitDir, 'info/exclude'), 'utf8')).toMatch(
            /secret\.txt\n$/,
          );
        },
      },
    );
    const again = expectOk(
      await s.services.ignore.ignore(s.session, { pattern: 'node_modules/', file: 'root' }),
    );
    expect(again.value.line).toBeNull();
    expectErr(
      await s.services.ignore.ignore(s.session, { pattern: '**/x/y', file: 'nested' }),
      'InvalidArgument',
    );
  });

  it.skipIf(process.platform === 'win32')(
    'refuses a nested ignore file behind a symlink that leads outside the worktree',
    async () => {
      const s = await open();
      const outside = await mkdtemp(join(tmpdir(), 'ga-outside-'));
      try {
        await symlink(outside, join(s.repo.path, 'linked'));
        expectErr(
          await s.services.ignore.ignore(s.session, {
            pattern: 'linked/sub/x.log',
            file: 'nested',
          }),
          'InvalidArgument',
        );
        expect(existsSync(join(outside, 'sub', '.gitignore'))).toBe(false);
        expect(existsSync(join(outside, '.gitignore'))).toBe(false);
      } finally {
        await rm(outside, { recursive: true, force: true });
      }
    },
  );

  it('refuses to undo when the ignore file changed since', async () => {
    const s = await open();
    expectOk(await s.services.ignore.ignore(s.session, { pattern: 'tmp/', file: 'root' }));
    await writeFile(join(s.repo.path, '.gitignore'), 'edited by hand\n');
    expectErr(await s.undo(), 'UndoConflict');
    expect(await readFile(join(s.repo.path, '.gitignore'), 'utf8')).toBe('edited by hand\n');
  });

  it('stops tracking files, keeping them; undo tracks them again', async () => {
    const s = await open();
    await roundTrip(s, () => s.services.ignore.stopTracking(s.session, ['src/a.ts']), {
      afterRun: () => {
        expect(existsSync(join(s.repo.path, 'src/a.ts'))).toBe(true);
      },
    });
  });
});

describe('hooks', () => {
  it('lists, disables and enables hooks; undo restores the state', async () => {
    const s = await open((b) => b.hook('pre-commit', 'exit 0'));
    const view = expectOk(await s.services.hooks.list(s.session));
    expect(view.hooks.find((h) => h.name === 'pre-commit')?.enabled).toBe(true);
    expect(view.configured).toBeNull();
    const file = join(view.path, 'pre-commit');
    await roundTrip(s, () => s.services.hooks.setEnabled(s.session, 'pre-commit', false), {
      changes: false,
      afterRun: () => {
        expect(existsSync(file)).toBe(false);
      },
      afterUndo: () => {
        expect(existsSync(file)).toBe(true);
      },
    });
    expectOk(await s.undo());
    await roundTrip(s, () => s.services.hooks.setEnabled(s.session, 'pre-commit', true), {
      changes: false,
      afterRun: async () => {
        expect((await stat(file)).mode & 0o111).not.toBe(0);
      },
    });
    expectErr(await s.services.hooks.setEnabled(s.session, 'no-such-hook', true), 'NotFound');
    expectErr(await s.services.hooks.setEnabled(s.session, '../escape', true), 'InvalidArgument');
  });

  it('sets core.hooksPath; undo restores the default', async () => {
    const s = await open();
    await mkdir(join(s.repo.path, '.githooks'));
    await roundTrip(s, () => s.services.hooks.setHooksPath(s.session, '.githooks'), {
      changes: false,
      afterRun: async () => {
        expect(expectOk(await s.services.hooks.list(s.session)).configured).toBe('.githooks');
      },
      afterUndo: async () => {
        expect(expectOk(await s.services.hooks.list(s.session)).configured).toBeNull();
      },
    });
    expectOk(await s.services.hooks.setHooksPath(s.session, null));
  });
});

describe('init', () => {
  it('creates a repository with .gitignore, licence and README from the catalogue', async () => {
    const lib = await RepoFixture.in(env).commit('x', { allowEmpty: true }).build();
    cleanups.push(() => lib.dispose());
    const engines = await realGitEngineFactory(lib);
    cleanups.push(() => engines.dispose());
    const engine = engines.engine();
    const service = new InitService({
      discovery: engine.discovery,
      fs: nodeFileSystem,
      clock: realClock,
    });
    const dir = join(await tempDir(), 'new project');
    const r = expectOk(
      await service.init(dir, {
        initialBranch: 'trunk',
        gitignoreTemplates: ['Node', 'macOS'],
        licence: { id: 'MIT', holder: 'Ada Lovelace', year: 2026 },
        readme: true,
      }),
    );
    expect(r.created).toEqual(['.gitignore', 'LICENSE', 'README.md']);
    expect(await readFile(join(dir, 'README.md'), 'utf8')).toBe('# new project\n');
    expect(await readFile(join(dir, 'LICENSE'), 'utf8')).toContain(
      'Copyright (c) 2026 Ada Lovelace',
    );
    const ignore = await readFile(join(dir, '.gitignore'), 'utf8');
    expect(ignore).toContain('node_modules/');
    expect(ignore).toContain('.DS_Store');
    const head = new TextDecoder()
      .decode((await lib.git(['symbolic-ref', 'HEAD'], { cwd: dir })).stdout)
      .trim();
    expect(head).toBe('refs/heads/trunk');
    expect(service.templates().licences).toEqual([...initTemplates.licences.keys()]);
  });

  it('keeps existing files and creates bare repositories without files', async () => {
    const lib = await RepoFixture.in(env).commit('x', { allowEmpty: true }).build();
    cleanups.push(() => lib.dispose());
    const engines = await realGitEngineFactory(lib);
    cleanups.push(() => engines.dispose());
    const engine = engines.engine();
    const service = new InitService({
      discovery: engine.discovery,
      fs: nodeFileSystem,
      clock: realClock,
    });
    const dir = await tempDir();
    await writeFile(join(dir, 'README.md'), 'mine\n');
    const r = expectOk(await service.init(dir, { readme: 'Title', licence: 'ISC' }));
    expect(r.skipped).toEqual(['README.md']);
    expect(await readFile(join(dir, 'README.md'), 'utf8')).toBe('mine\n');
    const bare = expectOk(
      await service.init(join(await tempDir(), 'bare.git'), { bare: true, readme: true }),
    );
    expect(bare.info.isBare).toBe(true);
    expect(bare.created).toEqual([]);
    expectErr(await service.init(join(dir, 'x'), { licence: 'GPL-9' }), 'InvalidArgument');
    expect(existsSync(join(dir, 'x'))).toBe(false);
  });
});
