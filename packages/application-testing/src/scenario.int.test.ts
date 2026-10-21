/**
 * scenario() on real fixture repositories (git-fixtures), served from fakes and from a
 * real-git engine factory.
 */
import { existsSync } from 'node:fs';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import type { EngineFactory } from '@git-averse/application';
import { parseRepoId, unsafeRepoPath, type RepositoryInfo } from '@git-averse/domain';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarioNames,
  withExternalGit,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { GitEngine, RepositoryDiscoveryPort } from '@git-averse/ports';
import {
  FakeClock,
  InMemoryReadModel,
  defaultCapabilities,
  scenarioFromSnapshot,
} from '@git-averse/testing';

import { scenario, type RepoSource } from './scenario.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const lines = (bytes: Uint8Array) =>
  new TextDecoder()
    .decode(bytes)
    .split('\n')
    .filter((l) => l !== '');

/** Discovery through real git (`rev-parse`), as the CLI engine does it. */
function gitDiscovery(repo: Repo): RepositoryDiscoveryPort {
  const unsupported = () =>
    err(AppError.create({ code: 'Unsupported', message: { key: 't', fallback: 'not in tests' } }));
  return {
    discover: async (path): AsyncResult<RepositoryInfo> => {
      const r = await repo.git(
        [
          'rev-parse',
          '--path-format=absolute',
          '--git-dir',
          '--git-common-dir',
          '--show-toplevel',
          '--is-shallow-repository',
        ],
        { cwd: path, expectFail: true },
      );
      if (r.code !== 0) {
        return err(
          AppError.create({
            code: 'NotARepository',
            message: { key: 'n', fallback: 'not a repo' },
          }),
        );
      }
      const [gitDir = '', commonDir = '', top = '', shallow = 'false'] = lines(r.stdout);
      const id = parseRepoId('scenario-int');
      if (!id.ok) return id;
      return ok({
        id: id.value,
        worktree: unsafeRepoPath(top),
        gitDir: unsafeRepoPath(gitDir),
        commonDir: unsafeRepoPath(commonDir),
        isBare: false,
        isShallow: shallow === 'true',
        objectFormat: 'sha1',
      });
    },
    head: () =>
      Promise.resolve(
        err(AppError.create({ code: 'Unsupported', message: { key: 't', fallback: 'x' } })),
      ),
    operationState: () => Promise.resolve(unsupported()),
    init: () => Promise.resolve(unsupported()),
  };
}

/** The factory a CLI engine would be: real-git discovery and a read engine over the snapshot. */
function cliFactory(repoRef: { current?: Repo }): EngineFactory & { created: number } {
  const factory = {
    created: 0,
    discover: (path: string) => {
      if (repoRef.current === undefined) throw new Error('repo not built yet');
      return gitDiscovery(repoRef.current).discover(path);
    },
    create: async (): AsyncResult<GitEngine> => {
      factory.created++;
      const repo = repoRef.current;
      if (repo === undefined) throw new Error('repo not built yet');
      const model = new InMemoryReadModel(
        scenarioFromSnapshot(await repo.snapshot(), repo, { id: 'scenario-int' }),
      );
      return ok({
        capabilities: defaultCapabilities,
        discovery: gitDiscovery(repo),
        graph: model.graph,
        log: model.log,
        refs: model.refs,
        status: model.status,
        diff: model.diff,
        blob: model.blob,
        history: model.history,
        config: model.config,
        dispose: () => Promise.resolve(),
      });
    },
  };
  return factory;
}

function requireRepo(ref: { current?: Repo }): Repo {
  if (ref.current === undefined) throw new Error('repo not built yet');
  return ref.current;
}

describe('scenario().withFakes()', () => {
  it("opens a named scenario as an InMemoryReadModel built from the repository's snapshot", async () => {
    const s = await scenario().repo('basic').withFakes().open();
    try {
      expect(s.readModel).toBeInstanceOf(InMemoryReadModel);
      const real = s.repo;
      expect(real).toBeDefined();
      if (real === undefined) return;
      const snapshot = await real.snapshot();
      const model = s.readModel;
      expect(model?.data.commits.map((c) => c.oid).sort()).toEqual(
        snapshot.commits.map((c) => c.oid).sort(),
      );
      expect(s.info.worktree).toBe(real.path);
      expect((await s.state()).refs).toEqual((await real.state()).refs);
      expect((await s.state()).head).toEqual((await real.state()).head);
      expect(await s.state()).toEqual(s.stateBefore);
    } finally {
      await s.dispose();
    }
  });

  it('loads file contents of every commit into the model', async () => {
    const s = await scenario().repo('basic').open();
    const data = s.readModel?.data;
    const head = (await s.state()).head.oid ?? '';
    const decode = (b: Uint8Array | undefined) => new TextDecoder().decode(b);
    expect(decode(data?.blobs[`${head}:README.md`])).toBe('hello world\n');
    expect(decode(data?.blobs[`${head}:docs/guide.md`])).toBe('# Guide\n');
    const first = data?.commits.find((c) => c.parents.length === 0);
    expect(decode(data?.blobs[`${first?.oid ?? ''}:README.md`])).toBe('hello\n');
    expect(data?.blobs[`${first?.oid ?? ''}:docs/guide.md`]).toBeUndefined();
    await s.dispose();
  });

  it('defaults to the basic scenario and withFakes', async () => {
    const s = await scenario().open();
    expect(s.readModel).toBeDefined();
    expect(s.stateBefore?.head.kind).toBe('branch');
    await s.dispose();
  });

  it('removes the repository and its git environment on dispose', async () => {
    const s = await scenario().repo('basic').open();
    const path = s.repo?.path ?? '';
    expect(existsSync(join(path, '.git'))).toBe(true);
    await s.dispose();
    expect(existsSync(path)).toBe(false);
  });

  it('accepts a fixture builder and leaves its environment to the caller', async () => {
    const builder = RepoFixture.in(env).commit('a', { files: { 'só espaço/ü file.txt': 'x\n' } });
    const s = await scenario().repo(builder).open();
    expect(s.readModel?.data.commits).toHaveLength(1);
    expect(Object.keys((await s.state()).trackedHashes)).toEqual(['só espaço/ü file.txt']);
    const path = s.repo?.path ?? '';
    await s.dispose();
    expect(existsSync(path)).toBe(false);
    // The caller's environment is still usable.
    const again = await RepoFixture.in(env)
      .commit('a', { files: { 'f.txt': '1' } })
      .build();
    await again.dispose();
  });

  it.each(scenarioNames)(
    'opens scenario %s',
    async (name) => {
      const s = await scenario().repo(name).open();
      try {
        expect(s.registry.list()).toHaveLength(1);
        expect(s.stateBefore).toBeDefined();
      } finally {
        await s.dispose();
      }
    },
    60_000,
  );

  it('emitChange on a fixture repository refreshes through the real scheduler', async () => {
    const s = await scenario().repo('basic').open();
    await s.emitChange(['README.md']);
    expect(s.recorded.events.ofType('repo.changed')).toHaveLength(1);
    expect(s.recorded.calls.some((c) => c.port === 'status')).toBe(true);
    await s.dispose();
  });

  it('uses the clock given through configure', async () => {
    const clock = new FakeClock();
    const s = await scenario().repo('basic').configure({ clock }).open();
    expect(s.clock).toBe(clock);
    await s.dispose();
  });

  it('run/undo/redo answer Unsupported until a pipeline is bound', async () => {
    const s = await scenario().repo('basic').open();
    for (const r of [await s.run({ type: 'commit', params: {} }), await s.undo(), await s.redo()]) {
      expect(!r.ok && r.error.code).toBe('Unsupported');
    }
    await s.dispose();
  });

  it('run/undo/redo delegate to the bound runner, and state() sees what it changed', async () => {
    const log: string[] = [];
    const s = await scenario()
      .repo('basic')
      .withCommands((session) => ({
        run: async (spec) => {
          log.push(`run ${spec.type}`);
          const model = session.readModel;
          model?.mutate((d) => {
            d.refs = d.refs.filter((r) => !r.name.endsWith('/feature'));
          });
          return ok({});
        },
        undo: () => {
          log.push('undo');
          return Promise.resolve(ok({}));
        },
        redo: () => {
          log.push('redo');
          return Promise.resolve(ok({}));
        },
      }))
      .open();
    const before = await s.state();
    await s.run({ type: 'branch.delete', params: { name: 'feature' } });
    await s.undo();
    await s.redo();
    expect(log).toEqual(['run branch.delete', 'undo', 'redo']);
    const after = await s.state();
    expect(Object.keys(before.refs)).toContain('refs/heads/feature');
    expect(Object.keys(after.refs)).not.toContain('refs/heads/feature');
    expect(before).toEqual(s.stateBefore);
    await s.dispose();
  });
});

describe('scenario().withRealGit(factory)', () => {
  it('opens a RepoFixture scenario end to end on the real repository', async () => {
    const ref: { current?: Repo } = {};
    const factory = cliFactory(ref);
    const builder = RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .commit('b', { files: { 'b.txt': 'b\n' } });
    // The factory needs the built repository: a source that remembers what it built.
    const source: RepoSource = {
      build: async () => {
        ref.current = await builder.build();
        return ref.current;
      },
    };
    const s = await scenario().repo(source).withRealGit(factory).open();
    try {
      expect(factory.created).toBe(1);
      expect(s.readModel).toBeUndefined();
      expect(s.info.worktree).toBe(s.repo?.path);
      const real = s.repo;
      if (real === undefined) throw new Error('repo expected');

      // A file written in the worktree is reported and refreshed.
      await real.writeFile('c.txt', 'c\n');
      await s.emitChange(['c.txt']);
      expect(s.recorded.events.ofType('repo.changed').at(-1)?.areas).toContain('worktree');
      expect(s.recorded.calls.some((c) => c.port === 'status')).toBe(true);

      // A commit by another process changes refs; the fingerprint of the real git dir differs.
      const refsBefore = s.generations.current().refs;
      await withExternalGit(real, async (git) => {
        await git(['add', 'c.txt']);
        await git(['commit', '-m', 'external']);
      });
      await s.emitChange(['.git/refs/heads/main', '.git/HEAD', '.git/index']);
      expect(s.recorded.events.ofType('refresh.failed')).toEqual([]);
      expect(s.generations.current().refs).toBeGreaterThan(refsBefore);

      // state() reads the real repository: it moved, and stateBefore stayed.
      const now = await s.state();
      expect(now).toEqual(await real.state());
      expect(now.head.oid).not.toBe(s.stateBefore?.head.oid);
    } finally {
      await s.dispose();
    }
  }, 60_000);

  it('cleans up and rejects when the engine cannot be created', async () => {
    let path = '';
    const ref: { current?: Repo } = {};
    const builder = RepoFixture.in(env).commit('a', { files: { 'a.txt': 'a\n' } });
    const source: RepoSource = {
      build: async () => {
        ref.current = await builder.build();
        path = ref.current.path;
        return ref.current;
      },
    };
    const failing: EngineFactory = {
      discover: (p) => gitDiscovery(requireRepo(ref)).discover(p),
      create: () =>
        Promise.resolve(
          err(AppError.create({ code: 'GitNotFound', message: { key: 'g', fallback: 'no git' } })),
        ),
    };
    await expect(scenario().repo(source).withRealGit(failing).open()).rejects.toThrow(
      /GitNotFound/,
    );
    expect(existsSync(path)).toBe(false);
  }, 60_000);
});
