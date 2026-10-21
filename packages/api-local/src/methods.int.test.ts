/**
 * Every method family of the local group on real temporary repositories: the call changes the
 * repository as git sees it, `undo.undo` restores the previous state and `undo.redo` the new one.
 */
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  removeWithRetry,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';

import { bootLocal, must, type LocalRig } from './__fixtures__/rig.js';
import type { CommandResultDto } from './schemas.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const rigs: LocalRig[] = [];
const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const r of rigs.splice(0).reverse()) await r.dispose();
  for (const c of cleanups.splice(0).reverse()) await c();
});

type Builder = ReturnType<typeof RepoFixture.in>;

async function boot(build?: (b: Builder) => Builder): Promise<LocalRig> {
  const base = RepoFixture.in(env)
    .commit('a', {
      files: { 'README.md': 'hello\n', 'a.txt': 'a\n', 'src/x.ts': 'x\n', 'b.txt': 'b\n' },
    })
    .commit('b', { files: { 'a.txt': 'a2\n' } });
  const rig = await bootLocal(build === undefined ? base : build(base));
  rigs.push(rig);
  return rig;
}

const git = async (rig: LocalRig, args: string[]) =>
  new TextDecoder().decode((await rig.stack.repo.git(args)).stdout).trim();
const read = (rig: LocalRig, rel: string) => readFile(join(rig.stack.repo.path, rel), 'utf8');
const write = (rig: LocalRig, rel: string, text: string) =>
  writeFile(join(rig.stack.repo.path, rel), text);

/**
 * Runs `call`, checks the state changed, undoes (state equals the one before) and redoes (state
 * equals the one after).
 */
async function roundTrip(
  rig: LocalRig,
  call: () => Promise<
    | { ok: true; value: CommandResultDto }
    | { ok: false; error: { code: string; message: { fallback: string } } }
  >,
  o: { changes?: boolean; check?: () => Promise<void>; leave?: 'undone' } = {},
): Promise<CommandResultDto> {
  const before = await rig.stack.state();
  const result = must(await call());
  const after = await rig.stack.state();
  if (o.changes !== false) expect(after).not.toEqual(before);
  expect(result.journalEntryId).toBeDefined();
  await o.check?.();
  must(await rig.client.call('undo.undo', { repoId: rig.repoId }));
  expect(await rig.stack.state()).toEqual(before);
  if (o.leave === 'undone') return result;
  must(await rig.client.call('undo.redo', { repoId: rig.repoId }));
  expect(await rig.stack.state()).toEqual(after);
  await o.check?.();
  return result;
}

describe('branch.*', () => {
  it('creates, renames, checks out and deletes branches, each undoable', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    const created = await roundTrip(rig, () =>
      client.call('branch.create', { repoId, name: 'feature/x', startPoint: 'HEAD~1' }),
    );
    expect((created.value as { ref: string }).ref).toBe('refs/heads/feature/x');
    expect(await git(rig, ['rev-parse', 'feature/x'])).toBe(
      await git(rig, ['rev-parse', 'HEAD~1']),
    );

    await roundTrip(rig, () =>
      client.call('branch.rename', { repoId, from: 'feature/x', to: 'feature/y' }),
    );
    await roundTrip(rig, () =>
      client.call('branch.checkout', { repoId, target: 'feature/y', policy: 'refuse' }),
    );
    expect(await git(rig, ['branch', '--show-current'])).toBe('feature/y');
    await roundTrip(rig, () =>
      client.call('branch.checkout', { repoId, target: 'main', createBranch: undefined }),
    );
    await roundTrip(rig, () => client.call('branch.delete', { repoId, names: ['feature/y'] }));
  });

  it('setUpstream sets and unsets the tracking branch', async () => {
    const rig = await boot();
    await rig.stack.repo.git(['update-ref', 'refs/remotes/origin/main', 'HEAD']);
    await rig.stack.repo.git(['config', 'remote.origin.url', 'https://example.invalid/r.git']);
    await rig.stack.repo.git([
      'config',
      'remote.origin.fetch',
      '+refs/heads/*:refs/remotes/origin/*',
    ]);
    const { client, repoId } = rig;
    await roundTrip(
      rig,
      () => client.call('branch.setUpstream', { repoId, branch: 'main', upstream: 'origin/main' }),
      {
        changes: false,
        check: async () => {
          expect(await git(rig, ['config', '--get', 'branch.main.remote'])).toBe('origin');
        },
      },
    );
  });

  it('refuses a checkout over local changes with the refuse policy (typed error)', async () => {
    const rig = await boot((b) => b.branch('other', { at: 'a' }));
    await write(rig, 'a.txt', 'dirty\n');
    const r = await rig.client.call('branch.checkout', {
      repoId: rig.repoId,
      target: 'other',
      policy: 'refuse',
    });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('UnstagedChanges');
  });

  it('invalid names are rejected by the handler as InvalidArgument', async () => {
    const rig = await boot();
    const r = await rig.client.call('branch.create', { repoId: rig.repoId, name: 'bad name..x' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });
});

describe('tag.*', () => {
  it('creates (lightweight and annotated), moves, renames and deletes tags', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    await roundTrip(rig, () => client.call('tag.create', { repoId, name: 'v1', target: 'HEAD~1' }));
    await roundTrip(rig, () =>
      client.call('tag.create', { repoId, name: 'v2', message: 'Release 2\n\nNotes.' }),
    );
    await roundTrip(rig, () => client.call('tag.move', { repoId, name: 'v1', target: 'HEAD' }));
    await roundTrip(rig, () => client.call('tag.rename', { repoId, from: 'v1', to: 'v1.0' }));
    await roundTrip(rig, () => client.call('tag.delete', { repoId, names: ['v1.0', 'v2'] }));
  });
});

describe('stash.*', () => {
  it('pushes, lists, applies, pops, renames and drops', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    await write(rig, 'a.txt', 'wip\n');
    const pushed = await roundTrip(rig, () =>
      client.call('stash.push', { repoId, message: 'wip' }),
    );
    expect((pushed.value as { oid: string }).oid).toMatch(/^[0-9a-f]{40}$/);
    expect(await read(rig, 'a.txt')).toBe('a2\n');

    await write(rig, 'b.txt', 'second change\n');
    must(await client.call('stash.push', { repoId, message: 'second' }));
    const listed = must(await client.call('stash.list', { repoId })).stashes;
    expect(listed.map((s) => s.message)).toEqual(['On main: second', 'On main: wip']);
    expect(listed.map((s) => s.index)).toEqual([0, 1]);

    await roundTrip(rig, () => client.call('stash.apply', { repoId, index: 1 }));
    // A rename keeps the stash commit (only the reflog message changes, which the observable
    // state does not include), so check the message instead.
    const messages = async () =>
      must(await client.call('stash.list', { repoId })).stashes.map((s) => s.message);
    await roundTrip(
      rig,
      () => client.call('stash.rename', { repoId, index: 0, message: 'renamed' }),
      {
        changes: false,
        check: async () => {
          expect(await messages()).toEqual(['renamed', 'On main: wip']);
        },
      },
    );
    await roundTrip(rig, () => client.call('stash.pop', { repoId, index: 0 }));
    await roundTrip(rig, () => client.call('stash.drop', { repoId, indices: [0] }));
  });

  it('applyPaths restores single files from an entry', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    await write(rig, 'a.txt', 'stashed a\n');
    await write(rig, 'b.txt', 'stashed b\n');
    must(await client.call('stash.push', { repoId }));
    await roundTrip(rig, () =>
      client.call('stash.applyPaths', { repoId, index: 0, paths: ['b.txt'] }),
    );
    expect(await read(rig, 'b.txt')).toBe('stashed b\n');
    expect(await read(rig, 'a.txt')).toBe('a2\n');
  });

  it('a missing entry is NotFound', async () => {
    const rig = await boot();
    const r = await rig.client.call('stash.apply', { repoId: rig.repoId, index: 3 });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('NotFound');
  });
});

describe('history.*', () => {
  it('resets in every mode and reverts a commit', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    for (const mode of ['soft', 'mixed', 'hard'] as const) {
      await roundTrip(rig, () => client.call('history.reset', { repoId, target: 'HEAD~1', mode }), {
        leave: 'undone',
      });
    }
    await roundTrip(rig, () =>
      client.call('history.revert', { repoId, oids: [rig.stack.repo.oid('b')] }),
    );
    expect(await git(rig, ['log', '-1', '--format=%s'])).toContain('Revert');
  });

  it('revert with a bad object id is rejected at the boundary with the field path', async () => {
    const rig = await boot();
    const r = await rig.client.call('history.revert', { repoId: rig.repoId, oids: ['nope'] });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('InvalidArgument');
      expect(JSON.stringify(r.error.details)).toContain('oids[0]');
    }
  });
});

describe('staging.*', () => {
  it('stageHunks, unstage, clean and restore', async () => {
    const rig = await boot((b) =>
      b.commit('lines', {
        files: {
          'long.txt': Array.from({ length: 40 }, (_, i) => `line ${String(i)}`).join('\n') + '\n',
        },
      }),
    );
    const { client, repoId } = rig;
    const lines = Array.from({ length: 40 }, (_, i) => `line ${String(i)}`);
    lines[2] = 'CHANGED 2';
    lines[35] = 'CHANGED 35';
    await write(rig, 'long.txt', lines.join('\n') + '\n');

    await roundTrip(rig, () =>
      client.call('staging.stageHunks', {
        repoId,
        selection: { path: 'long.txt', hunks: [{ index: 0 }] },
        context: 3,
      }),
    );
    const cached = await git(rig, ['diff', '--cached', '--numstat']);
    expect(cached).toBe('1\t1\tlong.txt');
    must(
      await client.call('staging.stageHunks', {
        repoId,
        selection: { path: 'long.txt', hunks: [{ index: 0 }] },
      }),
    );
    await roundTrip(rig, () =>
      client.call('staging.unstageHunks', {
        repoId,
        selection: { path: 'long.txt', hunks: [{ index: 0 }] },
      }),
    );

    await write(rig, 'junk.tmp', 'junk\n');
    await roundTrip(rig, () => client.call('staging.clean', { repoId }), {
      changes: false,
      check: async () => {
        expect(existsSync(join(rig.stack.repo.path, 'junk.tmp'))).toBe(false);
      },
    });
    expect(existsSync(join(rig.stack.repo.path, 'junk.tmp'))).toBe(false);

    await roundTrip(rig, () =>
      client.call('staging.restore', { repoId, oid: rig.stack.repo.oid('a'), paths: ['a.txt'] }),
    );
  });

  it('applyPatch and revertHunk', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    const patch = [
      'diff --git a/README.md b/README.md',
      '--- a/README.md',
      '+++ b/README.md',
      '@@ -1 +1,2 @@',
      ' hello',
      '+patched',
      '',
    ].join('\n');
    await roundTrip(rig, () => client.call('staging.applyPatch', { repoId, patch, index: true }));
    await roundTrip(rig, () =>
      client.call('staging.revertHunk', {
        repoId,
        oid: rig.stack.repo.oid('b'),
        selection: { path: 'a.txt', hunks: [{ index: 0 }] },
      }),
    );
  });

  it('accepts absolute paths inside the worktree and refuses paths outside', async () => {
    const rig = await boot();
    const { client, repoId, stack } = rig;
    await write(rig, 'README.md', 'edited\n');
    must(
      await client.call('staging.stage', { repoId, paths: [join(stack.repo.path, 'README.md')] }),
    );
    expect(await git(rig, ['diff', '--cached', '--name-only'])).toBe('README.md');
    const outside = await client.call('staging.stage', { repoId, paths: ['/etc/passwd'] });
    expect(outside.ok).toBe(false);
    if (!outside.ok) expect(outside.error.code).toBe('InvalidArgument');
  });
});

describe('commit.*', () => {
  it('amendMessage rewords; previewTrailers and template answer', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    await roundTrip(rig, () => client.call('commit.amendMessage', { repoId, message: 'Reworded' }));
    expect(must(await client.call('commit.template', { repoId }))).toEqual({
      text: '',
      source: 'none',
    });
    const preview = must(
      await client.call('commit.previewTrailers', {
        message: 'Subject',
        coAuthors: [{ name: 'Ada', email: 'ada@example.com' }],
      }),
    );
    expect(preview.message).toContain('Co-authored-by: Ada <ada@example.com>');
  });

  it('reports NothingToCommit', async () => {
    const rig = await boot();
    const r = await rig.client.call('commit.create', { repoId: rig.repoId, message: 'nothing' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('NothingToCommit');
  });

  it('reads the commit template without comment lines', async () => {
    const rig = await boot((b) => b.config('commit.template', '.gitmessage'));
    await write(rig, '.gitmessage', 'Subject here\n# a comment\nbody\n');
    const t = must(await rig.client.call('commit.template', { repoId: rig.repoId }));
    expect(t.source).toBe('repo');
    expect(t.text).toBe('Subject here\nbody');
  });
});

describe('worktree.*', () => {
  it('adds, lists, locks, unlocks and removes a worktree', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    const dir = await mkdtemp(join(tmpdir(), 'ga-wt-'));
    cleanups.push(() => removeWithRetry(dir));
    const path = join(dir, 'wt with space');
    await roundTrip(rig, () =>
      client.call('worktree.add', { repoId, path, newBranch: 'wt-branch' }),
    );
    const listed = must(await client.call('worktree.list', { repoId })).worktrees;
    expect(
      listed.some((w) => w.branch === 'refs/heads/wt-branch' || w.path.endsWith('wt with space')),
    ).toBe(true);
    const lockedState = async () =>
      must(await client.call('worktree.list', { repoId })).worktrees.find((w) =>
        w.path.endsWith('wt with space'),
      )?.locked;
    await roundTrip(rig, () => client.call('worktree.lock', { repoId, path, reason: 'busy' }), {
      changes: false,
      check: async () => {
        expect(await lockedState()).toEqual({ reason: 'busy' });
      },
    });
    await roundTrip(rig, () => client.call('worktree.unlock', { repoId, path }), {
      changes: false,
      check: async () => {
        expect(await lockedState()).toBeUndefined();
      },
    });
    must(await client.call('worktree.remove', { repoId, path, force: true }));
    expect(must(await client.call('worktree.list', { repoId })).worktrees).toHaveLength(1);
    must(await client.call('worktree.prune', { repoId }));
  });
});

describe('submodule.*', () => {
  it('adds, lists and removes a submodule', async () => {
    const lib = await RepoFixture.in(env)
      .commit('lib', { files: { 'lib.txt': 'lib\n' } })
      .build();
    cleanups.push(() => lib.dispose());
    const rig = await boot();
    const { client, repoId } = rig;
    await roundTrip(rig, () =>
      client.call('submodule.add', { repoId, url: lib.path, path: 'vendor/lib' }),
    );
    const listed = must(await client.call('submodule.list', { repoId })).submodules;
    expect(listed.map((s) => s.path)).toEqual(['vendor/lib']);
    must(await client.call('commit.create', { repoId, message: 'add lib' }));
    must(await client.call('submodule.update', { repoId, paths: ['vendor/lib'] }));
    await roundTrip(rig, () => client.call('submodule.remove', { repoId, path: 'vendor/lib' }));
  });
});

describe('ignore.*, hooks.*', () => {
  it('ignore.add and stopTracking', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    const added = await roundTrip(
      rig,
      () => client.call('ignore.add', { repoId, pattern: '*.log', file: 'root' }),
      {
        changes: false,
        check: async () => {
          expect(await read(rig, '.gitignore')).toContain('*.log');
        },
      },
    );
    expect((added.value as { file: string }).file).toBe('.gitignore');
    await roundTrip(rig, () => client.call('ignore.add', { repoId, pattern: 'secret.txt' }), {
      changes: false,
    });
    await roundTrip(rig, () => client.call('ignore.stopTracking', { repoId, paths: ['b.txt'] }));
    expect(existsSync(join(rig.stack.repo.path, 'b.txt'))).toBe(true);
  });

  it('hooks.list, setEnabled and setPath', async () => {
    const rig = await boot((b) => b.hook('pre-commit', 'exit 0', { exit: 0 }));
    const { client, repoId } = rig;
    const view = must(await client.call('hooks.list', { repoId }));
    expect(view.hooks.find((h) => h.name === 'pre-commit')?.enabled).toBe(true);
    const enabled = async () =>
      must(await client.call('hooks.list', { repoId })).hooks.find((h) => h.name === 'pre-commit')
        ?.enabled;
    await roundTrip(
      rig,
      () => client.call('hooks.setEnabled', { repoId, name: 'pre-commit', enabled: false }),
      {
        changes: false,
        check: async () => {
          expect(await enabled()).toBe(false);
        },
      },
    );
    await roundTrip(rig, () => client.call('hooks.setPath', { repoId, path: '.githooks' }), {
      changes: false,
      check: async () => {
        expect(must(await client.call('hooks.list', { repoId })).configured).not.toBeNull();
      },
    });
  });
});

describe('init.*', () => {
  it('init.templates lists the catalogue; init.create creates a repository with templates', async () => {
    const rig = await boot();
    const { client } = rig;
    const templates = must(await client.call('init.templates', {}));
    expect(templates.gitignore).toContain('Node');
    expect(templates.licences).toContain('MIT');

    const dir = await mkdtemp(join(tmpdir(), 'ga-init-'));
    cleanups.push(() => removeWithRetry(dir));
    const target = join(dir, 'new repo');
    const created = must(
      await client.call('init.create', {
        path: target,
        initialBranch: 'trunk',
        gitignoreTemplates: ['Node'],
        licence: { id: 'MIT', holder: 'Ada' },
        readme: true,
      }),
    );
    expect(created.info.worktree).toBe(target);
    expect(created.created.sort()).toEqual(['.gitignore', 'LICENSE', 'README.md']);
    expect(await readFile(join(target, 'LICENSE'), 'utf8')).toContain('Ada');
    expect(await readFile(join(target, '.git', 'HEAD'), 'utf8')).toContain('refs/heads/trunk');
  });
});

describe('commands.*', () => {
  it('commands.run runs any kind; commands.list describes the registered handlers', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    await write(rig, 'README.md', 'via run\n');
    const r = must(
      await client.call('commands.run', {
        repoId,
        spec: { type: 'stage', params: { paths: ['README.md'] } },
      }),
    );
    expect(r.journalEntryId).toBeDefined();
    expect(await git(rig, ['diff', '--cached', '--name-only'])).toBe('README.md');

    const list = must(await client.call('commands.list', {})).commands;
    expect(list.find((c) => c.type === 'stage')).toEqual({
      type: 'stage',
      kind: 'local',
      undoable: true,
      cancellable: 'queued-only',
    });
    expect(list.map((c) => c.type)).toContain('signing.configure');
  });

  it('commands.run rejects bad params with the field path, and unknown kinds', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    const bad = await client.call('commands.run', {
      repoId,
      spec: { type: 'branch.create', params: { name: 42 } },
    } as never);
    expect(bad.ok).toBe(false);
    if (!bad.ok) {
      expect(bad.error.code).toBe('InvalidArgument');
      expect(JSON.stringify(bad.error.details)).toContain('spec.params.name');
    }
    const unknown = await client.call('commands.run', {
      repoId,
      spec: { type: 'format.disk', params: {} },
    } as never);
    expect(unknown.ok).toBe(false);
  });

  it('undo.prune keeps the newest entries; undo on an empty journal is NotFound', async () => {
    const rig = await boot();
    const { client, repoId } = rig;
    const empty = await client.call('undo.undo', { repoId });
    expect(empty.ok).toBe(false);
    if (!empty.ok) expect(empty.error.code).toBe('NotFound');

    for (const name of ['t1', 't2', 't3']) must(await client.call('tag.create', { repoId, name }));
    must(await client.call('undo.prune', { repoId, count: 1 }));
    const entries = must(await client.call('undo.entries', { repoId })).entries;
    expect(entries).toHaveLength(1);
    expect((entries[0]?.params as { name: string }).name).toBe('t3');
  });
});
