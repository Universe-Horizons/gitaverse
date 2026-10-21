/** Contract of {@link SubmodulePort} (ADR-0003 layer C). */
import { stat } from 'node:fs/promises';
import { join } from 'node:path';

import { expect, it } from 'vitest';

import { RepoFixture, type Repo } from '@git-averse/git-fixtures';
import type { SubmodulePort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  readWorktree,
  rel,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

/** The local config entries about submodules (empty when none). */
async function submoduleConfig(repo: Repo): Promise<string> {
  const r = await repo.git(['config', '--local', '--get-regexp', '^submodule\\.'], {
    expectFail: true,
  });
  return new TextDecoder().decode(r.stdout).trim();
}

async function exists(path: string): Promise<boolean> {
  try {
    await stat(path);
    return true;
  } catch {
    return false;
  }
}

export const submoduleContract = defineContract<SubmodulePort, WriteSubject<SubmodulePort>>(
  'SubmodulePort',
  (make) => {
    it('lists submodules with name, path, url and state', async () => {
      const { port, info, repo } = await make('submodules');
      const list = unwrap(await port.list(info));
      expect(list).toHaveLength(1);
      expect(list[0]).toMatchObject({ name: 'lib', path: 'vendor/lib', state: 'initialized' });
      expect(list[0]?.head).toBe(await git(repo, ['rev-parse', 'HEAD:vendor/lib']));
      expect(unwrap(await port.list((await make('basic')).info))).toEqual([]);
    });

    it('adds a submodule from a local repository', async () => {
      const { port, info, repo, env } = await make('basic');
      const source = await RepoFixture.in(env)
        .commit('s', { files: { 's.txt': 's\n' } })
        .build();
      try {
        const added = unwrap(
          await port.add(info, { url: source.path, path: rel('deps/with space'), name: 'dep' }),
        );
        expect(added).toMatchObject({ name: 'dep', path: 'deps/with space', state: 'initialized' });
        expect(added.head).toBe(source.oid('s'));
        expect(await readWorktree(repo, 'deps/with space/s.txt')).toBe('s\n');
        expect(await git(repo, ['config', '--file', '.gitmodules', 'submodule.dep.path'])).toBe(
          'deps/with space',
        );
      } finally {
        await source.dispose();
      }
    });

    it('refuses URLs starting with "-" and paths that exist', async () => {
      const { port, info } = await make('submodules');
      expectErr(
        await port.add(info, { url: '--upload-pack=evil', path: rel('x') }),
        'InvalidArgument',
      );
      expectErr(
        await port.add(info, { url: 'https://example.invalid/x.git', path: rel('vendor/lib') }),
        'PreconditionFailed',
      );
    });

    it('deinitialises, re-initialises and updates', async () => {
      const { port, info, repo } = await make('submodules');
      unwrap(await port.deinit(info, rel('vendor/lib'), { force: true }));
      expect(unwrap(await port.list(info))[0]?.state).toBe('uninitialized');
      expect(await readWorktree(repo, 'vendor/lib/lib.txt')).toBeNull();
      unwrap(await port.init(info, [rel('vendor/lib')]));
      expect(await submoduleConfig(repo)).toContain('submodule.lib.url');
      unwrap(await port.update(info, { paths: [rel('vendor/lib')] }));
      expect(unwrap(await port.list(info))[0]?.state).toBe('initialized');
      expect(await readWorktree(repo, 'vendor/lib/lib.txt')).toBe('library\n');
      unwrap(await port.deinit(info, rel('vendor/lib'), { force: false }));
      unwrap(await port.update(info, { init: true, recursive: true }));
      expect(unwrap(await port.list(info))[0]?.state).toBe('initialized');
      unwrap(await port.init(info));
    });

    it('removes a submodule leaving no residue', async () => {
      const { port, info, repo } = await make('submodules');
      unwrap(await port.remove(info, rel('vendor/lib')));
      expect(unwrap(await port.list(info))).toEqual([]);
      expect(await submoduleConfig(repo)).toBe('');
      expect(await exists(join(repo.commonDir, 'modules', 'lib'))).toBe(false);
      expect(await exists(join(repo.path, 'vendor', 'lib'))).toBe(false);
      expect(await git(repo, ['ls-files', '--stage'])).not.toContain('160000');
      expect(await readWorktree(repo, '.gitmodules')).not.toContain('lib');
      expectErr(await port.remove(info, rel('vendor/lib')), 'NotFound');
    });

    it('removes an uninitialised submodule too', async () => {
      const { port, info, repo } = await make('submodules');
      unwrap(await port.deinit(info, rel('vendor/lib'), { force: true }));
      unwrap(await port.remove(info, rel('vendor/lib')));
      expect(await submoduleConfig(repo)).toBe('');
      expect(await git(repo, ['ls-files', '--stage'])).not.toContain('160000');
    });
  },
);
