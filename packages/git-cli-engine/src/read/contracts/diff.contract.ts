/** Contract of `DiffPort` (two-phase diffs). */
import { expect, it } from 'vitest';

import {
  unsafeRepoRelativePath,
  unsafeRevspec,
  type FileDiff,
  type FileDiffSummary,
} from '@git-averse/domain';
import type { DiffPort, DiffSpec } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  collect,
  drainOk,
  errCode,
  unbornScenarios,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;

const row = (f: FileDiffSummary): (string | number | boolean | undefined)[] => [
  f.status,
  f.path,
  f.origPath,
  f.additions,
  f.deletions,
  f.binary,
];

const lineTexts = (f: FileDiff): string[] =>
  f.hunks.flatMap((h) => h.lines.map((l) => `${l.kind}:${l.text}`));

export const diffContract = defineContract<DiffPort, ReadSubject<DiffPort>>('DiffPort', (make) => {
  it.each(allScenarios)(
    '%s: HEAD against itself is empty; working-tree diffs need a working tree',
    async (scenario) => {
      const { port, info } = await make(scenario);
      const same = await port.summary(
        info,
        { kind: 'range', from: rev('HEAD'), to: rev('HEAD') },
        {},
      );
      if (unbornScenarios.has(scenario)) expect(errCode(same)).toBe('UnknownRevision');
      else expect(unwrapOk(same)).toEqual({ files: [], truncated: false });
      for (const spec of [{ kind: 'worktree' }, { kind: 'index' }, { kind: 'head' }] as const) {
        const r = await port.summary(info, spec, {});
        if (scenario === 'bare') expect(errCode(r)).toBe('Unsupported');
        else expect(unwrapOk(r).truncated).toBe(false);
      }
    },
  );

  it('commit against its first parent; a root commit against the empty tree', async () => {
    const s = await make('basic');
    const c = unwrapOk(await s.port.summary(s.info, { kind: 'commit', oid: s.oid('c') }, {}));
    expect(c.truncated).toBe(false);
    expect(c.files).toHaveLength(1);
    expect(c.files[0]).toMatchObject({
      path: 'docs/guide.md',
      status: 'A',
      additions: 1,
      deletions: 0,
      binary: false,
      modeNew: '100644',
    });
    const a = unwrapOk(await s.port.summary(s.info, { kind: 'commit', oid: s.oid('a') }, {}));
    expect(a.files.map(row)).toEqual([
      ['A', 'README.md', undefined, 1, 0, false],
      ['A', 'src/index.ts', undefined, 1, 0, false],
    ]);
  });

  it('file hunks with line numbers; range summaries', async () => {
    const s = await make('basic');
    const file = unwrapOk(
      await s.port.file(s.info, { kind: 'commit', oid: s.oid('b') }, path('README.md'), {}),
    );
    expect(file.status).toBe('M');
    expect(lineTexts(file)).toEqual(['del:hello', 'add:hello world']);
    expect(file.hunks[0]?.header).toMatchObject({
      oldStart: 1,
      oldLines: 1,
      newStart: 1,
      newLines: 1,
    });
    expect(file.eol).toBe('lf');
    expect(file.truncated).toBe(false);
    const range = unwrapOk(
      await s.port.summary(s.info, { kind: 'range', from: rev('HEAD~2'), to: rev('HEAD') }, {}),
    );
    expect(range.files.map((f) => f.path)).toEqual(['README.md', 'docs/guide.md']);
    expect(
      errCode(await s.port.file(s.info, { kind: 'commit', oid: s.oid('b') }, path('nope.txt'), {})),
    ).toBe('NotFound');
  });

  it('a given parent and context lines', async () => {
    const s = await make('basic');
    const spec: DiffSpec = { kind: 'commit', oid: s.oid('c'), parent: s.oid('a') };
    const sum = unwrapOk(await s.port.summary(s.info, spec, {}));
    expect(sum.files.map((f) => f.path)).toEqual(['README.md', 'docs/guide.md']);
    const f = unwrapOk(await s.port.file(s.info, spec, path('README.md'), { context: 0 }));
    expect(lineTexts(f)).toEqual(['del:hello', 'add:hello world']);
  });

  it('dirty-tree: worktree, index and HEAD diffs', async () => {
    const s = await make('dirty-tree');
    const worktree = unwrapOk(await s.port.summary(s.info, { kind: 'worktree' }, {}));
    expect(worktree.files.map((f) => [f.status, f.path])).toEqual([
      ['D', 'deleted.txt'],
      ['M', 'tracked.txt'],
    ]);
    const index = unwrapOk(await s.port.summary(s.info, { kind: 'index' }, {}));
    expect(index.files.map((f) => [f.status, f.path])).toEqual([
      ['A', 'added.txt'],
      ['D', 'gone.txt'],
      ['M', 'staged.txt'],
    ]);
    const head = unwrapOk(await s.port.summary(s.info, { kind: 'head' }, {}));
    expect(head.files.map((f) => [f.status, f.path])).toEqual([
      ['A', 'added.txt'],
      ['D', 'deleted.txt'],
      ['D', 'gone.txt'],
      ['M', 'staged.txt'],
      ['M', 'tracked.txt'],
    ]);
    const tracked = unwrapOk(
      await s.port.file(s.info, { kind: 'worktree' }, path('tracked.txt'), {}),
    );
    expect(lineTexts(tracked)).toEqual(['context:one', 'add:unstaged change']);
    const vsWorktree = unwrapOk(
      await s.port.summary(s.info, { kind: 'commitVsWorktree', oid: s.oid('a') }, {}),
    );
    expect(vsWorktree.files.map((f) => f.path)).toContain('tracked.txt');
  });

  it('renames: detected by default, paired in file diffs, off on request', async () => {
    const s = await make('renames');
    const b = unwrapOk(await s.port.summary(s.info, { kind: 'commit', oid: s.oid('b') }, {}));
    expect(b.files.map((f) => [f.status, f.origPath, f.path, f.similarity])).toEqual([
      ['R', 'old-name.txt', 'new-name.txt', 100],
    ]);
    const file = unwrapOk(
      await s.port.file(s.info, { kind: 'commit', oid: s.oid('b') }, path('new-name.txt'), {}),
    );
    expect(file.status).toBe('R');
    expect(file.origPath).toBe('old-name.txt');
    expect(file.hunks).toEqual([]);
    const off = unwrapOk(
      await s.port.summary(s.info, { kind: 'commit', oid: s.oid('b') }, { renames: false }),
    );
    expect(off.files.map((f) => [f.status, f.path])).toEqual([
      ['A', 'new-name.txt'],
      ['D', 'old-name.txt'],
    ]);
    const dir = unwrapOk(await s.port.summary(s.info, { kind: 'commit', oid: s.oid('c') }, {}));
    expect(dir.files.map((f) => [f.status, f.origPath, f.path])).toEqual([
      ['R', 'dir/one.txt', 'renamed-dir/one.txt'],
      ['R', 'dir/two.txt', 'renamed-dir/two.txt'],
    ]);
  });

  it('binary files have no counts and no hunks', async () => {
    const s = await make('binary');
    const b = unwrapOk(await s.port.summary(s.info, { kind: 'commit', oid: s.oid('b') }, {}));
    expect(b.files.map(row)).toEqual([['M', 'image.png', undefined, undefined, undefined, true]]);
    const file = unwrapOk(
      await s.port.file(s.info, { kind: 'commit', oid: s.oid('b') }, path('image.png'), {}),
    );
    expect(file.binary).toBe(true);
    expect(file.hunks).toEqual([]);
  });

  it('unicode and space paths round-trip through summaries and patches', async () => {
    const s = await make('unicode-paths');
    const a = unwrapOk(await s.port.summary(s.info, { kind: 'commit', oid: s.oid('a') }, {}));
    expect(a.files.map((f) => f.path).sort()).toEqual(
      [
        "apostrophe'and#hash.txt",
        'café.txt',
        'emoji-😀.txt',
        'with space/file name.txt',
        '[glob]{set}.txt',
        '日本語/ファイル.md',
      ].sort(),
    );
    for (const f of a.files) {
      const d = unwrapOk(
        await s.port.file(s.info, { kind: 'commit', oid: s.oid('a') }, f.path, {}),
      );
      expect(d.path).toBe(f.path);
      expect(d.status).toBe('A');
    }
    const patches = await drainOk(
      s.port.patch(s.info, { kind: 'commit', oid: s.oid('a') }, [], {}),
    );
    expect(patches).toHaveLength(6);
  });

  it('crlf content keeps its line endings', async () => {
    const s = await make('crlf');
    const w = unwrapOk(
      await s.port.file(s.info, { kind: 'commit', oid: s.oid('a') }, path('windows.txt'), {}),
    );
    expect(w.eol).toBe('crlf');
    expect(lineTexts(w)).toEqual(['add:one\r', 'add:two\r', 'add:three\r']);
    const m = unwrapOk(
      await s.port.file(s.info, { kind: 'commit', oid: s.oid('a') }, path('mixed.txt'), {}),
    );
    expect(m.eol).toBe('mixed');
  });

  it('maxBytes truncates a file diff but still counts its lines', async () => {
    const s = await make('renames');
    const f = unwrapOk(
      await s.port.file(s.info, { kind: 'commit', oid: s.oid('a') }, path('old-name.txt'), {
        maxBytes: 10,
      }),
    );
    expect(f.truncated).toBe(true);
    expect(f.additions).toBe(10);
  });

  it('patch streams the requested files in diff order', async () => {
    const s = await make('basic');
    const all = await drainOk(
      s.port.patch(s.info, { kind: 'range', from: rev('HEAD~2'), to: rev('HEAD') }, [], {}),
    );
    expect(all.map((f) => f.path)).toEqual(['README.md', 'docs/guide.md']);
    const one = await drainOk(
      s.port.patch(
        s.info,
        { kind: 'range', from: rev('HEAD~2'), to: rev('HEAD') },
        [path('docs/guide.md')],
        {},
      ),
    );
    expect(one.map((f) => f.path)).toEqual(['docs/guide.md']);
    const none = await drainOk(
      s.port.patch(
        s.info,
        { kind: 'range', from: rev('HEAD~2'), to: rev('HEAD') },
        [path('nope')],
        {},
      ),
    );
    expect(none).toEqual([]);
  });

  it('merges: first parent by default, every parent with "all"; combinedSummary', async () => {
    const s = await make('octopus');
    const first = unwrapOk(
      await s.port.summary(s.info, { kind: 'commit', oid: s.oid('octopus') }, {}),
    );
    expect(first.files.map((f) => f.path)).toEqual(['one.txt', 'three.txt', 'two.txt']);
    const all = unwrapOk(
      await s.port.summary(s.info, { kind: 'commit', oid: s.oid('octopus'), parent: 'all' }, {}),
    );
    // Every file of the octopus merge comes from exactly one side: none differs from all parents.
    expect(all.files).toEqual([]);
    const combined = unwrapOk(await s.port.combinedSummary(s.info, [s.oid('octopus')], {}));
    expect(combined.files.map((f) => f.path)).toEqual(['one.txt', 'three.txt', 'two.txt']);
    const multi = unwrapOk(
      await s.port.combinedSummary(s.info, [s.oid('b2'), s.oid('m'), s.oid('b1')], {}),
    );
    expect(multi.files.map((f) => f.path)).toEqual(['main.txt', 'one.txt', 'two.txt']);
    expect(unwrapOk(await s.port.combinedSummary(s.info, [], {})).files).toEqual([]);
  });

  it('conflict: unmerged paths appear in worktree and index diffs', async () => {
    const s = await make('conflict');
    const w = unwrapOk(await s.port.summary(s.info, { kind: 'worktree' }, {}));
    expect(w.files.some((f) => f.path === 'conflict.txt' && f.status === 'U')).toBe(true);
    const file = unwrapOk(
      await s.port.file(s.info, { kind: 'worktree' }, path('conflict.txt'), {}),
    );
    expect(file.path).toBe('conflict.txt');
    const i = unwrapOk(await s.port.summary(s.info, { kind: 'index' }, {}));
    expect(i.files.map((f) => [f.status, f.path])).toEqual([['U', 'conflict.txt']]);
  });

  it('an unborn HEAD diffs against the empty tree', async () => {
    const s = await make('empty');
    expect(unwrapOk(await s.port.summary(s.info, { kind: 'head' }, {})).files).toEqual([]);
    expect(unwrapOk(await s.port.summary(s.info, { kind: 'index' }, {})).files).toEqual([]);
  });

  it('errors: unknown revisions, stash entries and invalid options', async () => {
    const s = await make('basic');
    expect(
      errCode(
        await s.port.summary(s.info, { kind: 'range', from: rev('nope'), to: rev('HEAD') }, {}),
      ),
    ).toBe('UnknownRevision');
    expect(errCode(await s.port.summary(s.info, { kind: 'stash', index: 0 }, {}))).toBe(
      'UnknownRevision',
    );
    expect(errCode(await s.port.summary(s.info, { kind: 'stash', index: -1 }, {}))).toBe(
      'InvalidArgument',
    );
    expect(
      errCode(await s.port.summary(s.info, { kind: 'commit', oid: s.oid('c') }, { context: -1 })),
    ).toBe('InvalidArgument');
    const { completion } = await collect(
      s.port.patch(s.info, { kind: 'range', from: rev('nope'), to: rev('HEAD') }, [], {}),
    );
    expect(errCode(completion)).toBe('UnknownRevision');
  });

  it('an aborted signal is Cancelled', async () => {
    const s = await make('basic');
    const signal = abortedSignal();
    const spec: DiffSpec = { kind: 'commit', oid: s.oid('b') };
    expect(errCode(await s.port.summary(s.info, spec, {}, { signal }))).toBe('Cancelled');
    expect(errCode(await s.port.file(s.info, spec, path('README.md'), {}, { signal }))).toBe(
      'Cancelled',
    );
    expect(
      errCode((await collect(s.port.patch(s.info, spec, [], {}, { signal }))).completion),
    ).toBe('Cancelled');
  });
});
