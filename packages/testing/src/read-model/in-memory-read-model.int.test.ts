/**
 * Integration: the in-memory read model against real git (isolated fixture environment).
 *
 * - the smoke read contract bound to `InMemoryReadModel` built from `RepoFixture.snapshot()`;
 * - object ids computed by `scenarioBuilder` equal real git's for the same recipe;
 * - lsTree/blob ids, commit diffs (numstat) and walk orders agree with git on fixture scenarios.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { oidFromBytes, unsafeOid, unsafeRevspec, type Oid } from '@git-averse/domain';
import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import { drain, unwrapOk } from '../__fixtures__/helpers.js';

import { scenarioFromSnapshot } from './from-snapshot.js';
import { blobId } from './git-objects.js';
import { InMemoryReadModel } from './in-memory-read-model.js';
import { readEngineSmokeContract } from './read-engine-smoke.contract.js';
import { scenarioBuilder } from './scenario-builder.js';
import { blobKey, type ScenarioData } from './scenario-data.js';

let env: IsolatedGitEnv;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});

afterAll(async () => {
  await env.dispose();
});

const text = (b: Uint8Array): string => new TextDecoder().decode(b);

async function gitText(repo: Repo, args: readonly string[]): Promise<string> {
  return text((await repo.git(args)).stdout);
}

/** File contents and non-default modes of every commit, read with real git. */
async function contentsOf(
  repo: Repo,
  oids: readonly string[],
): Promise<{ blobs: Record<string, Uint8Array>; modes: Record<string, string> }> {
  const blobs: Record<string, Uint8Array> = {};
  const modes: Record<string, string> = {};
  const cache = new Map<string, Uint8Array>();
  for (const oid of oids) {
    const listing = await gitText(repo, ['ls-tree', '-r', '-z', oid]);
    for (const rec of listing.split('\0')) {
      const m = /^(\d+) (\w+) ([0-9a-f]+)\t([\s\S]+)$/.exec(rec);
      if (m === null) continue;
      const [, mode = '', type = '', id = '', path = ''] = m;
      const key = blobKey(oid, path);
      if (type === 'blob') {
        let bytes = cache.get(id);
        if (bytes === undefined) {
          bytes = (await repo.git(['cat-file', 'blob', id])).stdout;
          cache.set(id, bytes);
        }
        blobs[key] = bytes;
      } else {
        // A gitlink: the fake models it as a file whose mode is 160000.
        blobs[key] = new Uint8Array();
      }
      if (mode !== '100644') modes[key] = mode;
    }
  }
  return { blobs, modes };
}

/** `ScenarioData` of a built fixture repository: snapshot plus contents read from git. */
async function scenarioOf(repo: Repo): Promise<ScenarioData> {
  const snapshot = await repo.snapshot();
  const { blobs, modes } = await contentsOf(
    repo,
    snapshot.commits.map((c) => c.oid),
  );
  const data = scenarioFromSnapshot(snapshot, repo, { blobs });
  data.modes = modes;
  return data;
}

readEngineSmokeContract.bind({
  label: 'in-memory, RepoFixture snapshot',
  make: async (scenario) => {
    const repo = await scenarios[scenario](RepoFixture.in(env)).build();
    try {
      const data = await scenarioOf(repo);
      return {
        port: new InMemoryReadModel(data),
        info: data.repo,
        repo,
        dispose: () => repo.dispose(),
      };
    } catch (e) {
      await repo.dispose();
      throw e;
    }
  },
});

describe('scenarioBuilder object ids equal real git', () => {
  it('for the basic history (commits, trees, nested directories)', async () => {
    const repo = await scenarios.basic(RepoFixture.in(env)).build();
    try {
      const b = scenarioBuilder()
        .commit('a', { files: { 'README.md': 'hello\n', 'src/index.ts': 'export {};\n' } })
        .commit('b', { files: { 'README.md': 'hello world\n' } })
        .commit('c', { files: { 'docs/guide.md': '# Guide\n' } });
      for (const label of ['a', 'b', 'c']) expect(b.oid(label), label).toBe(repo.oid(label));
      const data = b.build();
      for (const c of data.commits) {
        expect(c.tree).toBe((await gitText(repo, ['rev-parse', `${c.oid}^{tree}`])).trim());
      }
    } finally {
      await repo.dispose();
    }
  });

  it('for unicode, spaces, deletions and multi-paragraph messages', async () => {
    const files = {
      'café.txt': 'accent\n',
      '日本語/ファイル.md': 'japanese\n',
      'with space/file name.txt': 'spaces\r\nand crlf\r\n',
      'emoji-😀.txt': 'emoji\n',
      'no-eol.txt': 'no final newline',
      'empty.txt': '',
    };
    const message = 'Subject line\n\nBody paragraph one.\n\nBody two.';
    const repo = await RepoFixture.in(env)
      .commit('one', { files, message })
      .commit('two', { files: { 'café.txt': 'changed\n' }, remove: ['empty.txt'] })
      .build();
    try {
      const b = scenarioBuilder()
        .commit('one', { files, message })
        .commit('two', { files: { 'café.txt': 'changed\n', 'empty.txt': null } });
      expect(b.oid('one')).toBe(repo.oid('one'));
      expect(b.oid('two')).toBe(repo.oid('two'));
    } finally {
      await repo.dispose();
    }
  });

  it('for sha256 repositories', async () => {
    const repo = await scenarios.sha256(RepoFixture.in(env)).build();
    try {
      const b = scenarioBuilder({ objectFormat: 'sha256' })
        .commit('a', { files: { 'README.md': 'hello\n' } })
        .commit('b', { files: { 'README.md': 'hello world\n' } });
      expect(b.oid('b')).toBe(repo.oid('b'));
      expect(b.oid('b')).toHaveLength(64);
    } finally {
      await repo.dispose();
    }
  });
});

describe('InMemoryReadModel from snapshots agrees with git', () => {
  it('blob ids and lsTree of every commit (unicode-paths)', async () => {
    const repo = await scenarios['unicode-paths'](RepoFixture.in(env)).build();
    try {
      const data = await scenarioOf(repo);
      const m = new InMemoryReadModel(data);
      for (const c of data.commits) {
        const real = (await gitText(repo, ['ls-tree', '-z', c.oid]))
          .split('\0')
          .filter((x) => x !== '')
          .map((rec) => {
            const [meta = '', path = ''] = rec.split('\t');
            const [mode, type, oid] = meta.split(' ');
            return `${mode ?? ''} ${type ?? ''} ${oid ?? ''} ${path}`;
          });
        const fake = unwrapOk(await m.blob.lsTree(data.repo, unsafeRevspec(c.oid))).map(
          (e) => `${e.mode === '040000' ? '040000' : e.mode} ${e.type} ${e.oid} ${e.path}`,
        );
        expect(fake).toEqual(real);
        // The commit's tree id is the root tree id the fake computes.
        expect(c.tree).toBe((await gitText(repo, ['rev-parse', `${c.oid}^{tree}`])).trim());
      }
      for (const [key, bytes] of Object.entries(data.blobs)) {
        const [oid = '', ...rest] = key.split(':');
        const path = rest.join(':');
        const real = (await gitText(repo, ['rev-parse', `${oid}:${path}`])).trim();
        expect(blobId(data.repo.objectFormat, bytes)).toBe(real);
      }
    } finally {
      await repo.dispose();
    }
  });

  it('commit numstat matches `git diff-tree --numstat` (renames, binary, unicode)', async () => {
    for (const name of ['renames', 'binary', 'unicode-paths', 'basic', 'crlf'] as const) {
      const repo = await scenarios[name](RepoFixture.in(env)).build();
      try {
        const data = await scenarioOf(repo);
        const m = new InMemoryReadModel(data);
        for (const c of data.commits) {
          const out = await gitText(repo, [
            '-c',
            'core.quotepath=off',
            'diff-tree',
            '--root',
            '-r',
            '-M100%',
            '--no-commit-id',
            '--numstat',
            '-z',
            c.oid,
          ]);
          // -z numstat: "<add>\t<del>\t<path>\0" or "<add>\t<del>\t\0<old>\0<new>\0".
          const real: string[] = [];
          const parts = out.split('\0');
          for (let i = 0; i < parts.length; i++) {
            const rec = parts[i] ?? '';
            if (rec === '') continue;
            const [add = '', del = '', path = ''] = rec.split('\t');
            if (path === '') {
              const from = parts[++i] ?? '';
              const to = parts[++i] ?? '';
              real.push(`${add} ${del} ${to} <- ${from}`);
            } else real.push(`${add} ${del} ${path}`);
          }
          const summary = unwrapOk(
            await m.diff.summary(data.repo, { kind: 'commit', oid: c.oid }, {}),
          );
          const fake = summary.files.map(
            (f) =>
              `${f.binary ? '-' : String(f.additions)} ${f.binary ? '-' : String(f.deletions)} ${f.path}${f.origPath === undefined ? '' : ` <- ${f.origPath}`}`,
          );
          expect(fake.sort(), `${name} ${c.oid}`).toEqual(real.sort());
        }
      } finally {
        await repo.dispose();
      }
    }
  });

  it('walk orders: date order equals git; topo order keeps children first (octopus)', async () => {
    const repo = await scenarios.octopus(RepoFixture.in(env)).build();
    try {
      const data = await scenarioOf(repo);
      const m = new InMemoryReadModel(data);
      const fakeDate = (await drain(m.log.search(data.repo, { refs: 'all' }))).map((c) => c.oid);
      const realDate = (await gitText(repo, ['rev-list', '--date-order', '--branches']))
        .trim()
        .split('\n');
      // Fixture dates are distinct and increasing, so --date-order is fully determined.
      expect(fakeDate).toEqual(realDate);
      const fakeTopo: Oid[] = [];
      for (const batch of await drain(
        m.graph.stream(data.repo, { include: [unsafeRevspec('HEAD')], exclude: [], order: 'topo' }),
      )) {
        for (let i = 0; i < batch.count; i++) {
          const bytes = batch.oids.subarray(i * batch.oidLen, (i + 1) * batch.oidLen);
          fakeTopo.push(unwrapOk(oidFromBytes(bytes)));
        }
      }
      expect(fakeTopo).toHaveLength(data.commits.length);
      const position = new Map(fakeTopo.map((o, i) => [o, i]));
      for (const c of data.commits) {
        for (const p of c.parents) {
          if (position.has(p))
            expect(position.get(p) ?? -1).toBeGreaterThan(position.get(c.oid) ?? -1);
        }
      }
      const merge = data.commits.find((c) => c.parents.length === 4);
      expect(merge).toBeDefined();
      const head = unwrapOk(await m.log.revParse(data.repo, unsafeRevspec('HEAD')));
      expect(head).toBe(repo.oid('octopus'));
      expect(unwrapOk(await m.log.revParse(data.repo, unsafeRevspec('HEAD^4')))).toBe(
        repo.oid('b3'),
      );
    } finally {
      await repo.dispose();
    }
  });

  it('annotated tags, stashes and worktrees come through the snapshot', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'f.txt': '1\n' } })
      .tag('v1', { message: 'release one' })
      .tag('light')
      .stash({ message: 'wip', files: { 'f.txt': '2\n' } })
      .worktree('wt-1', { detach: true })
      .build();
    try {
      const data = await scenarioOf(repo);
      const m = new InMemoryReadModel(data);
      const refs = unwrapOk(await m.refs.list(data.repo));
      const v1 = refs.find((r) => r.name === 'refs/tags/v1');
      expect(v1?.objectType).toBe('tag');
      expect(v1?.peeled).toBe(repo.oid('a'));
      expect(v1?.oid).toBe((await gitText(repo, ['rev-parse', 'refs/tags/v1'])).trim());
      expect(unwrapOk(await m.log.revParse(data.repo, unsafeRevspec('v1')))).toBe(repo.oid('a'));
      const stashes = unwrapOk(await m.refs.stashes(data.repo));
      expect(stashes).toHaveLength(1);
      expect(stashes[0]?.oid).toBe((await gitText(repo, ['rev-parse', 'refs/stash'])).trim());
      expect(data.worktrees).toHaveLength(2);
      expect(data.worktrees[1]?.isDetached).toBe(true);
    } finally {
      await repo.dispose();
    }
  });

  it.skipIf(isOs('win32'))('an executable file keeps its mode', async () => {
    const repo = await RepoFixture.in(env)
      .commit('a', { files: { 'run.sh': '#!/bin/sh\necho hi\n' } })
      .exec(['update-index', '--chmod=+x', '--', 'run.sh'])
      .commit('b', { message: 'make executable', allowEmpty: true })
      .build();
    try {
      const data = await scenarioOf(repo);
      const m = new InMemoryReadModel(data);
      const root = unwrapOk(await m.blob.lsTree(data.repo, unsafeRevspec('HEAD')));
      expect(root[0]?.mode).toBe('100755');
      const d = unwrapOk(
        await m.diff.summary(data.repo, { kind: 'commit', oid: unsafeOid(repo.oid('b')) }, {}),
      );
      expect(d.files[0]).toMatchObject({
        path: 'run.sh',
        status: 'M',
        modeOld: '100644',
        modeNew: '100755',
      });
    } finally {
      await repo.dispose();
    }
  });
});
