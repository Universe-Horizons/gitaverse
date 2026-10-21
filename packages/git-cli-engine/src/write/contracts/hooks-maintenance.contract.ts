/** Contracts of {@link HooksPort} and {@link MaintenancePort} (ADR-0003 layer C). */
import { chmod, mkdir, stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import type { HooksPort, MaintenancePort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import { expectErr, git, unwrap, type WriteSubject } from '../__fixtures__/contract-support.js';

async function exists(path: string): Promise<boolean> {
  try {
    await stat(path);
    return true;
  } catch {
    return false;
  }
}

export const hooksContract = defineContract<HooksPort, WriteSubject<HooksPort>>(
  'HooksPort',
  (make) => {
    it('resolves the default hooks directory and core.hooksPath (relative to the worktree)', async () => {
      const { port, info, repo } = await make('basic');
      expect(unwrap(await port.hooksPath(info))).toBe(join(repo.commonDir, 'hooks'));
      await repo.git(['config', 'core.hooksPath', '.githooks']);
      expect(unwrap(await port.hooksPath(info))).toBe(join(repo.path, '.githooks'));
      const absolute = join(repo.path, 'elsewhere', 'hooks');
      await repo.git(['config', 'core.hooksPath', absolute]);
      expect(unwrap(await port.hooksPath(info))).toBe(absolute);
    });

    it('lists active hooks as enabled and samples as disabled, sorted', async () => {
      const { port, info, repo } = await make('hooks-reject');
      const hooks = unwrap(await port.list(info));
      const byName = new Map(hooks.map((h) => [h.name, h]));
      expect(byName.get('pre-commit')).toEqual({
        name: 'pre-commit',
        path: join(repo.commonDir, 'hooks', 'pre-commit'),
        enabled: true,
      });
      expect(byName.get('commit-msg')?.enabled).toBe(true);
      expect(hooks.map((h) => h.name)).toEqual([...hooks.map((h) => h.name)].sort());
      const samples = hooks.filter((h) => h.path.endsWith('.sample'));
      expect(samples.every((h) => !h.enabled)).toBe(true);
    });

    it('reports a non-executable hook as disabled and ignores unknown files', async () => {
      const { port, info, repo } = await make('basic');
      const dir = join(repo.path, 'h');
      await mkdir(dir, { recursive: true });
      await writeFile(join(dir, 'pre-push'), '#!/bin/sh\n');
      await chmod(join(dir, 'pre-push'), 0o644);
      await writeFile(join(dir, 'README'), 'not a hook\n');
      await mkdir(join(dir, 'pre-commit.d'));
      await repo.git(['config', 'core.hooksPath', 'h']);
      const hooks = unwrap(await port.list(info));
      expect(hooks.map((h) => h.name)).toEqual(['pre-push']);
      expect(hooks[0]?.enabled).toBe(process.platform === 'win32');
    });

    it('returns an empty list when the hooks directory is missing', async () => {
      const { port, info, repo } = await make('basic');
      await repo.git(['config', 'core.hooksPath', 'missing-dir']);
      expect(unwrap(await port.list(info))).toEqual([]);
    });

    it('disables and enables by renaming, idempotently', async () => {
      const { port, info, repo } = await make('hooks-reject');
      const dir = join(repo.commonDir, 'hooks');
      unwrap(await port.setEnabled(info, 'pre-push', false));
      expect(await exists(join(dir, 'pre-push'))).toBe(false);
      expect(await exists(join(dir, 'pre-push.sample'))).toBe(true);
      unwrap(await port.setEnabled(info, 'pre-push', false));
      expect(unwrap(await port.list(info)).find((h) => h.name === 'pre-push')?.enabled).toBe(false);
      unwrap(await port.setEnabled(info, 'pre-push', true));
      unwrap(await port.setEnabled(info, 'pre-push', true));
      expect(unwrap(await port.list(info)).find((h) => h.name === 'pre-push')?.enabled).toBe(true);
    });

    it('enables a stock sample', async () => {
      const { port, info, repo } = await make('basic');
      const dir = join(repo.commonDir, 'hooks');
      await mkdir(dir, { recursive: true });
      await writeFile(join(dir, 'pre-rebase.sample'), '#!/bin/sh\nexit 0\n');
      await chmod(join(dir, 'pre-rebase.sample'), 0o755);
      unwrap(await port.setEnabled(info, 'pre-rebase', true));
      expect(unwrap(await port.list(info)).find((h) => h.name === 'pre-rebase')).toEqual({
        name: 'pre-rebase',
        path: join(dir, 'pre-rebase'),
        enabled: true,
      });
    });

    it('refuses names that are not one file name; NotFound for unknown hooks', async () => {
      const { port, info } = await make('basic');
      for (const bad of ['../evil', 'a/b', 'a\\b', '.hidden', '', 'x\0y', '..']) {
        expectErr(await port.setEnabled(info, bad, true), 'InvalidArgument');
      }
      expectErr(await port.setEnabled(info, 'post-nothing', true), 'NotFound');
    });
  },
);

export const maintenanceContract = defineContract<MaintenancePort, WriteSubject<MaintenancePort>>(
  'MaintenancePort',
  (make) => {
    describe('commit-graph', () => {
      it('has none at first, then one with changed-path filters after writing', async () => {
        const { port, info } = await make('basic');
        expect(unwrap(await port.hasCommitGraph(info))).toEqual({
          present: false,
          changedPaths: false,
        });
        unwrap(await port.writeCommitGraph(info, { changedPaths: true }));
        expect(unwrap(await port.hasCommitGraph(info))).toEqual({
          present: true,
          changedPaths: true,
        });
      });

      it('writes without changed paths', async () => {
        const { port, info } = await make('basic');
        unwrap(await port.writeCommitGraph(info, { changedPaths: false }));
        expect(unwrap(await port.hasCommitGraph(info))).toEqual({
          present: true,
          changedPaths: false,
        });
      });

      it('reads a split commit-graph chain', async () => {
        const { port, info, repo } = await make('basic');
        await repo.git(['commit-graph', 'write', '--reachable', '--split', '--changed-paths']);
        expect(unwrap(await port.hasCommitGraph(info))).toEqual({
          present: true,
          changedPaths: true,
        });
      });

      it('works in bare and sha256 repositories', async () => {
        for (const scenario of ['bare', 'sha256'] as const) {
          const { port, info } = await make(scenario);
          unwrap(await port.writeCommitGraph(info, { changedPaths: true }));
          expect(unwrap(await port.hasCommitGraph(info)).present).toBe(true);
        }
      });
    });

    describe('gc', () => {
      it('prunes unreachable objects with prune now', async () => {
        const { port, info, repo } = await make('basic');
        const written = await repo.git(['hash-object', '-w', '--stdin'], { stdin: 'dangling ✓\n' });
        const dangling = new TextDecoder().decode(written.stdout).trim();
        unwrap(await port.gc(info, { prune: 'now' }));
        const r = await repo.git(['cat-file', '-e', dangling], { expectFail: true });
        expect(r.code).not.toBe(0);
        expect(await git(repo, ['rev-parse', 'HEAD'])).toBe(repo.oid('c'));
      });

      it('runs with auto and refuses an invalid prune expiry', async () => {
        const { port, info } = await make('basic');
        unwrap(await port.gc(info, { auto: true }));
        expectErr(await port.gc(info, { prune: '' }), 'InvalidArgument');
      });
    });
  },
);
