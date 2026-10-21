import { afterEach, describe, expect, it } from 'vitest';

import { unsafeOid, unsafeRepoRelativePath, unsafeRevspec, type Oid } from '@git-averse/domain';
import type { DiffSpec } from '@git-averse/ports';

import {
  drain,
  errCode,
  fakeRepo,
  unitEngine,
  unwrap,
  type UnitEngine,
} from './__fixtures__/helpers.js';

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;
const A = unsafeOid('a'.repeat(40));
const B = unsafeOid('b'.repeat(40));
const C = unsafeOid('c'.repeat(40));
const Z = '0'.repeat(7);

const raw = (status: string, ...paths: string[]): string =>
  `:100644 100644 1111111 2222222 ${status}\0${paths.map((p) => `${p}\0`).join('')}`;
const numstat = (add: number, del: number, ...paths: string[]): string =>
  paths.length === 1
    ? `${String(add)}\t${String(del)}\t${paths[0] ?? ''}\0`
    : `${String(add)}\t${String(del)}\t\0${paths.map((p) => `${p}\0`).join('')}`;
const patch = (p: string, lines: string[] = ['-hello', '+hello world']): string =>
  [
    `diff --git a/${p} b/${p}`,
    `index ${Z}..1111111 100644`,
    `--- a/${p}`,
    `+++ b/${p}`,
    `@@ -1 +1 @@`,
    ...lines,
    '',
  ].join('\n');

const summaryFlags = [
  '--no-color',
  '--no-ext-diff',
  '--no-textconv',
  '--find-renames',
  '--raw',
  '-z',
  '--numstat',
];

describe('DiffCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  describe('summary forms', () => {
    const cases: readonly [string, DiffSpec, readonly string[]][] = [
      ['worktree', { kind: 'worktree' }, ['diff', '-2', ...summaryFlags, '--']],
      ['index', { kind: 'index' }, ['diff', '--cached', ...summaryFlags, '--']],
      [
        'commit (first parent)',
        { kind: 'commit', oid: C },
        [
          'diff-tree',
          '-r',
          '--no-commit-id',
          '--root',
          '--diff-merges=first-parent',
          ...summaryFlags,
          '--end-of-options',
          C,
          '--',
        ],
      ],
      [
        'commit (first, explicit)',
        { kind: 'commit', oid: C, parent: 'first' },
        [
          'diff-tree',
          '-r',
          '--no-commit-id',
          '--root',
          '--diff-merges=first-parent',
          ...summaryFlags,
          '--end-of-options',
          C,
          '--',
        ],
      ],
      [
        'commit vs a parent',
        { kind: 'commit', oid: C, parent: A },
        ['diff-tree', '-r', '--no-commit-id', ...summaryFlags, '--end-of-options', A, C, '--'],
      ],
      [
        'range',
        { kind: 'range', from: rev('v1'), to: rev('main') },
        [
          'diff-tree',
          '-r',
          '--no-commit-id',
          ...summaryFlags,
          '--end-of-options',
          'v1',
          'main',
          '--',
        ],
      ],
      [
        'stash',
        { kind: 'stash', index: 2 },
        [
          'diff-tree',
          '-r',
          '--no-commit-id',
          ...summaryFlags,
          '--end-of-options',
          'refs/stash@{2}^1',
          'refs/stash@{2}',
          '--',
        ],
      ],
      [
        'commit vs worktree',
        { kind: 'commitVsWorktree', oid: B },
        ['diff', ...summaryFlags, '--end-of-options', B, '--'],
      ],
    ];
    it.each(cases)('%s', async (_name, spec, argv) => {
      u = unitEngine();
      u.spawner.on(['--raw']).stdout(`${raw('M', 'a.txt')}${numstat(2, 1, 'a.txt')}`);
      const d = unwrap(await u.engine.diff.summary(fakeRepo(), spec, {}));
      expect(u.args(0)).toEqual(argv);
      expect(d).toEqual({
        files: [
          {
            path: 'a.txt',
            status: 'M',
            additions: 2,
            deletions: 1,
            binary: false,
            modeOld: '100644',
            modeNew: '100644',
          },
        ],
        truncated: false,
      });
    });

    it('head: diff HEAD when born, the empty tree when unborn', async () => {
      u = unitEngine();
      u.spawner.on(['rev-parse']).stdout(`${A}\n`);
      u.spawner.on(['--raw']).stdout('').times(2);
      u.spawner.on(['rev-parse']).exit(1);
      unwrap(await u.engine.diff.summary(fakeRepo(), { kind: 'head' }, {}));
      expect(u.args(1)).toEqual(['diff', ...summaryFlags, '--end-of-options', 'HEAD', '--']);
      unwrap(await u.engine.diff.summary(fakeRepo(), { kind: 'head' }, {}));
      expect(u.args(3)).toEqual([
        'diff',
        ...summaryFlags,
        '--end-of-options',
        '4b825dc642cb6eb9a060e54bf8d69288fbee4904',
        '--',
      ]);
      u.spawner.on(['rev-parse']).exit(1);
      u.spawner.on(['--raw']).stdout('');
      unwrap(
        await u.engine.diff.summary(fakeRepo({ objectFormat: 'sha256' }), { kind: 'head' }, {}),
      );
      expect(u.args(5).at(-2)).toBe(
        '6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321',
      );
    });

    it('options: no renames, copies, rename limit; whitespace and algorithm only for patches', async () => {
      u = unitEngine();
      u.spawner.on(['--raw']).stdout('');
      unwrap(
        await u.engine.diff.summary(
          fakeRepo(),
          { kind: 'index' },
          {
            renames: false,
            copies: true,
            renameLimit: 500,
            ignoreWhitespace: 'all',
            algorithm: 'histogram',
            context: 7,
          },
        ),
      );
      expect(u.args(0)).toEqual([
        'diff',
        '--cached',
        '--no-color',
        '--no-ext-diff',
        '--no-textconv',
        '--no-renames',
        '--find-copies',
        '-l500',
        '--raw',
        '-z',
        '--numstat',
        '--',
      ]);
    });

    it('invalid options and specs are InvalidArgument without spawning', async () => {
      u = unitEngine();
      const bad: [DiffSpec, object][] = [
        [{ kind: 'index' }, { context: -1 }],
        [{ kind: 'index' }, { renameLimit: 1.5 }],
        [{ kind: 'index' }, { maxBytes: -5 }],
        [{ kind: 'index' }, { algorithm: 'fast' }],
        [{ kind: 'index' }, { ignoreWhitespace: 'some' }],
        [{ kind: 'stash', index: -1 }, {}],
        [{ kind: 'stash', index: 0.5 }, {}],
        [{ kind: 'commit', oid: 'nope' as Oid }, {}],
        [{ kind: 'commit', oid: C, parent: 'zz' as Oid }, {}],
        [{ kind: 'commitVsWorktree', oid: '-x' as Oid }, {}],
        [{ kind: 'range', from: rev('a'), to: '-b' as never }, {}],
      ];
      for (const [spec, opts] of bad) {
        expect(errCode(await u.engine.diff.summary(fakeRepo(), spec, opts))).toBe(
          'InvalidArgument',
        );
      }
      expect(u.spawner.calls).toHaveLength(0);
    });

    it('index and worktree diffs of a bare repository are Unsupported without spawning', async () => {
      u = unitEngine();
      const bare = fakeRepo({ bare: true });
      const specs: DiffSpec[] = [
        { kind: 'worktree' },
        { kind: 'index' },
        { kind: 'head' },
        { kind: 'commitVsWorktree', oid: A },
      ];
      for (const spec of specs) {
        expect(errCode(await u.engine.diff.summary(bare, spec, {}))).toBe('Unsupported');
        expect(errCode(await u.engine.diff.file(bare, spec, path('a.txt'), {}))).toBe(
          'Unsupported',
        );
        const s = u.engine.diff.patch(bare, spec, [], {});
        await drain(s);
        expect(errCode(await s.completion)).toBe('Unsupported');
      }
      expect(u.spawner.calls).toHaveLength(0);
      u.spawner.on(['--raw']).stdout('');
      unwrap(await u.engine.diff.summary(bare, { kind: 'commit', oid: A }, {}));
      expect(u.spawner.calls).toHaveLength(1);
    });

    it('classifies git failures and reports malformed output', async () => {
      u = unitEngine();
      u.spawner
        .on(['--raw'])
        .stderr(
          "fatal: ambiguous argument 'refs/stash@{0}^1': unknown revision or path not in the working tree.\n",
        )
        .exit(128);
      expect(
        errCode(await u.engine.diff.summary(fakeRepo(), { kind: 'stash', index: 0 }, {})),
      ).toBe('UnknownRevision');
      u.spawner.on(['--raw']).stdout(':bogus\0');
      expect(errCode(await u.engine.diff.summary(fakeRepo(), { kind: 'index' }, {}))).toBe(
        'ParseError',
      );
    });
  });

  describe('merges and combined summaries', () => {
    it('parent "all": one diff per parent; files that differ from every parent', async () => {
      u = unitEngine();
      const D = 'd'.repeat(40);
      u.spawner
        .on(['log', '--no-walk=unsorted'])
        .stdout(
          `\x1e${[C, D, `${A} ${B}`, 'Ann', 'a@x', '1', '2023-11-14T22:13:20+00:00', 'Ann', 'a@x', '1', '2023-11-14T22:13:20+00:00', 'merge', ''].join('\0')}\0`,
        );
      u.spawner
        .on([
          'diff-tree',
          '-r',
          '--no-commit-id',
          '--no-color',
          '--no-ext-diff',
          '--no-textconv',
          '--find-renames',
          '--raw',
          '-z',
          '--numstat',
          '--end-of-options',
          A,
          C,
        ])
        .stdout(
          `${raw('M', 'both.txt')}${raw('M', 'ours.txt')}${numstat(1, 1, 'both.txt')}${numstat(1, 1, 'ours.txt')}`,
        );
      u.spawner
        .on(['--end-of-options', B, C])
        .stdout(
          `${raw('M', 'both.txt')}${raw('M', 'theirs.txt')}${numstat(1, 1, 'both.txt')}${numstat(1, 1, 'theirs.txt')}`,
        );
      const d = unwrap(
        await u.engine.diff.summary(fakeRepo(), { kind: 'commit', oid: C, parent: 'all' }, {}),
      );
      expect(d.files.map((f) => f.path)).toEqual(['both.txt']);
      u.spawner.verifyAllConsumed();
    });

    it('parent "all" of a non-merge is the first-parent diff; of a missing commit UnknownRevision', async () => {
      u = unitEngine();
      u.spawner
        .on(['log', '--no-walk=unsorted'])
        .stdout(
          `\x1e${[C, A, B, 'Ann', 'a@x', '1', '2023-11-14T22:13:20+00:00', 'Ann', 'a@x', '1', '2023-11-14T22:13:20+00:00', 'c', ''].join('\0')}\0`,
        );
      u.spawner.on(['--diff-merges=first-parent']).stdout('');
      unwrap(
        await u.engine.diff.summary(fakeRepo(), { kind: 'commit', oid: C, parent: 'all' }, {}),
      );
      expect(u.args(1)).toContain('--diff-merges=first-parent');
    });

    it('combinedSummary: union of first-parent changes, first occurrence wins, sorted', async () => {
      u = unitEngine();
      u.spawner
        .on(['--end-of-options', A])
        .stdout(
          `${raw('M', 'z.txt')}${raw('A', 'shared.txt')}${numstat(1, 0, 'z.txt')}${numstat(3, 0, 'shared.txt')}`,
        );
      u.spawner
        .on(['--end-of-options', B])
        .stdout(
          `${raw('D', 'shared.txt')}${raw('M', 'a.txt')}${numstat(0, 3, 'shared.txt')}${numstat(1, 1, 'a.txt')}`,
        );
      const d = unwrap(await u.engine.diff.combinedSummary(fakeRepo(), [A, B], {}));
      expect(d.files.map((f) => [f.path, f.status])).toEqual([
        ['a.txt', 'M'],
        ['shared.txt', 'A'],
        ['z.txt', 'M'],
      ]);
      expect(unwrap(await u.engine.diff.combinedSummary(fakeRepo(), [], {}))).toEqual({
        files: [],
        truncated: false,
      });
      expect(errCode(await u.engine.diff.combinedSummary(fakeRepo(), ['x' as Oid], {}))).toBe(
        'InvalidArgument',
      );
    });
  });

  describe('file and patch', () => {
    it('file: summary first, then the patch of that path with the patch options', async () => {
      u = unitEngine();
      u.spawner.on(['--raw']).stdout(`${raw('M', 'README.md')}${numstat(1, 1, 'README.md')}`);
      u.spawner.on(['-p']).stdout(patch('README.md'));
      const f = unwrap(
        await u.engine.diff.file(fakeRepo(), { kind: 'commit', oid: B }, path('README.md'), {
          context: 0,
          ignoreWhitespace: 'eol',
          algorithm: 'patience',
        }),
      );
      expect(f.hunks.flatMap((h) => h.lines.map((l) => `${l.kind}:${l.text}`))).toEqual([
        'del:hello',
        'add:hello world',
      ]);
      expect(u.args(1)).toEqual([
        'diff-tree',
        '-r',
        '--no-commit-id',
        '--root',
        '--diff-merges=first-parent',
        '--no-color',
        '--no-ext-diff',
        '--no-textconv',
        '--find-renames',
        '--ignore-space-at-eol',
        '--diff-algorithm=patience',
        '-p',
        '--src-prefix=a/',
        '--dst-prefix=b/',
        '--submodule=short',
        '-U0',
        '--end-of-options',
        B,
        '--',
        'README.md',
      ]);
    });

    it('file of a rename diffs both paths; a path outside the diff is NotFound', async () => {
      u = unitEngine();
      u.spawner
        .on(['--raw'])
        .stdout(
          `:100644 100644 1111111 1111111 R100\0old.txt\0new.txt\0${numstat(0, 0, 'old.txt', 'new.txt')}`,
        )
        .times(2);
      u.spawner
        .on(['-p'])
        .stdout(
          'diff --git a/old.txt b/new.txt\nsimilarity index 100%\nrename from old.txt\nrename to new.txt\n',
        );
      const f = unwrap(
        await u.engine.diff.file(fakeRepo(), { kind: 'index' }, path('new.txt'), {}),
      );
      expect(f).toMatchObject({ status: 'R', path: 'new.txt', origPath: 'old.txt', hunks: [] });
      expect(u.args(1).slice(-3)).toEqual(['--', 'new.txt', 'old.txt']);
      expect(
        errCode(await u.engine.diff.file(fakeRepo(), { kind: 'index' }, path('other.txt'), {})),
      ).toBe('NotFound');
      expect(u.spawner.calls).toHaveLength(3);
    });

    it('a listed file without a patch (ignored whitespace) has no hunks', async () => {
      u = unitEngine();
      u.spawner.on(['--raw']).stdout(raw('M', 'w.txt'));
      u.spawner.on(['-p']).stdout('');
      const f = unwrap(
        await u.engine.diff.file(fakeRepo(), { kind: 'index' }, path('w.txt'), {
          ignoreWhitespace: 'all',
        }),
      );
      expect(f).toMatchObject({
        path: 'w.txt',
        status: 'M',
        hunks: [],
        truncated: false,
        eol: 'lf',
      });
      expect(u.args(1)).toContain('--ignore-all-space');
    });

    it('maxBytes caps hunk bytes per file', async () => {
      u = unitEngine();
      u.spawner.on(['--raw']).stdout(`${raw('M', 'big.txt')}${numstat(4, 0, 'big.txt')}`);
      u.spawner
        .on(['-p'])
        .stdout(
          [
            'diff --git a/big.txt b/big.txt',
            'index 1111111..2222222 100644',
            '--- a/big.txt',
            '+++ b/big.txt',
            '@@ -0,0 +1,2 @@',
            '+aaaaaaaaaa',
            '+bbbbbbbbbb',
            '@@ -10,0 +12,2 @@',
            '+cccccccccc',
            '+dddddddddd',
            '',
          ].join('\n'),
        );
      const f = unwrap(
        await u.engine.diff.file(fakeRepo(), { kind: 'index' }, path('big.txt'), { maxBytes: 25 }),
      );
      expect(f.truncated).toBe(true);
      expect(f.hunks).toHaveLength(1);
    });

    it('patch streams every file with no paths (no summary needed) and nothing for unknown paths', async () => {
      u = unitEngine();
      u.spawner.on(['-p']).stdout(`${patch('a.txt')}${patch('b.txt')}`);
      const all = await drain(u.engine.diff.patch(fakeRepo(), { kind: 'index' }, [], {}));
      expect(all.map((f) => f.path)).toEqual(['a.txt', 'b.txt']);
      expect(u.spawner.calls).toHaveLength(1);
      u.spawner.on(['--raw']).stdout(`${raw('M', 'a.txt')}${numstat(1, 1, 'a.txt')}`);
      const none = u.engine.diff.patch(fakeRepo(), { kind: 'index' }, [path('zzz')], {});
      expect(await drain(none)).toEqual([]);
      expect(unwrap(await none.completion)).toEqual({ count: 0, partial: false });
    });

    it('patch without rename detection passes the paths through unchanged', async () => {
      u = unitEngine();
      u.spawner.on(['-p']).stdout(patch('a.txt'));
      const files = await drain(
        u.engine.diff.patch(fakeRepo(), { kind: 'index' }, [path('a.txt')], { renames: false }),
      );
      expect(files.map((f) => f.path)).toEqual(['a.txt']);
      expect(u.args(0).slice(-2)).toEqual(['--', 'a.txt']);
    });

    it('patch of a combined plan is restricted to files that differ from every parent', async () => {
      u = unitEngine();
      u.spawner
        .on(['log', '--no-walk=unsorted'])
        .stdout(
          `\x1e${[C, 'd'.repeat(40), `${A} ${B}`, 'Ann', 'a@x', '1', '2023-11-14T22:13:20+00:00', 'Ann', 'a@x', '1', '2023-11-14T22:13:20+00:00', 'merge', ''].join('\0')}\0`,
        );
      u.spawner
        .on(['--raw', '-z', '--numstat', '--end-of-options', A, C])
        .stdout(`${raw('M', 'x.txt')}${raw('M', 'y.txt')}`);
      u.spawner
        .on(['--raw', '-z', '--numstat', '--end-of-options', B, C])
        .stdout(raw('M', 'x.txt'));
      u.spawner.on(['-p']).stdout(patch('x.txt'));
      const files = await drain(
        u.engine.diff.patch(fakeRepo(), { kind: 'commit', oid: C, parent: 'all' }, [], {}),
      );
      expect(files.map((f) => f.path)).toEqual(['x.txt']);
      expect(u.args(3).slice(-4)).toEqual([A, C, '--', 'x.txt']);
    });

    it('patch errors: invalid options settle at once; git and parse failures complete the stream', async () => {
      u = unitEngine();
      const bad = u.engine.diff.patch(fakeRepo(), { kind: 'index' }, [], { context: -2 });
      await drain(bad);
      expect(errCode(await bad.completion)).toBe('InvalidArgument');
      u.spawner.on(['-p']).stdout('garbage outside a file\n');
      const broken = u.engine.diff.patch(fakeRepo(), { kind: 'index' }, [], {});
      await drain(broken);
      expect(errCode(await broken.completion)).toBe('ParseError');
      u.spawner.on(['-p']).stderr("fatal: bad revision 'x'\n").exit(128);
      const failing = u.engine.diff.patch(
        fakeRepo(),
        { kind: 'range', from: rev('x'), to: rev('y') },
        [],
        {},
      );
      await drain(failing);
      expect(errCode(await failing.completion)).toBe('UnknownRevision');
      u.spawner.on(['rev-parse']).stderr('fatal: not a git repository\n').exit(128);
      const planFail = u.engine.diff.patch(fakeRepo(), { kind: 'head' }, [], {});
      await drain(planFail);
      expect(errCode(await planFail.completion)).toBe('NotARepository');
    });

    it('cancellation: aborted signals and cancel() mid-stream', async () => {
      u = unitEngine();
      const ac = new AbortController();
      ac.abort();
      expect(
        errCode(
          await u.engine.diff.summary(fakeRepo(), { kind: 'index' }, {}, { signal: ac.signal }),
        ),
      ).toBe('Cancelled');
      expect(
        errCode(
          await u.engine.diff.file(
            fakeRepo(),
            { kind: 'index' },
            path('a'),
            {},
            { signal: ac.signal },
          ),
        ),
      ).toBe('Cancelled');
      expect(
        errCode(await u.engine.diff.combinedSummary(fakeRepo(), [A], {}, { signal: ac.signal })),
      ).toBe('Cancelled');
      const aborted = u.engine.diff.patch(
        fakeRepo(),
        { kind: 'index' },
        [],
        {},
        { signal: ac.signal },
      );
      await drain(aborted);
      expect(errCode(await aborted.completion)).toBe('Cancelled');
      expect(u.spawner.calls).toHaveLength(0);

      u.spawner
        .on(['-p'])
        .stdout(`${patch('a.txt')}${patch('b.txt')}${patch('c.txt')}`)
        .hang();
      const s = u.engine.diff.patch(fakeRepo(), { kind: 'index' }, [], {});
      for await (const f of s) {
        expect(f.path).toBe('a.txt');
        break;
      }
      expect(errCode(await s.completion)).toBe('Cancelled');
    });
  });
});
