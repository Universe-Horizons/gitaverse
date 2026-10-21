import { describe, expect, it } from 'vitest';

import {
  OID_A,
  OID_B,
  OID_C,
  bytes,
  expectParseError,
  nulTerminated,
  unwrap,
} from '../__fixtures__/bytes.js';

import { StatusV2Parser, type StatusV2Options } from './status-v2-parser.js';

const branchHeaders = ['# branch.oid ' + OID_A, '# branch.head main'];
const parse = (input: Uint8Array, opts: Partial<StatusV2Options> = {}) =>
  new StatusV2Parser().parseAll(input, { untrackedMode: 'all', ...opts });
const withHeaders = (...entries: readonly (string | Uint8Array)[]) =>
  nulTerminated(...branchHeaders, ...entries);

const ordinary = (xy: string, path: string, sub = 'N...', modes = '100644 100644 100644') =>
  `1 ${xy} ${sub} ${modes} ${OID_A} ${OID_B} ${path}`;

describe('StatusV2Parser', () => {
  it('parses a clean branch', () => {
    expect(unwrap(parse(withHeaders()))).toEqual({
      head: { kind: 'branch', ref: 'refs/heads/main', oid: OID_A },
      entries: [],
      untrackedMode: 'all',
      truncated: false,
    });
  });

  it('parses unborn and detached HEADs', () => {
    expect(
      unwrap(parse(nulTerminated('# branch.oid (initial)', '# branch.head main'))).head,
    ).toEqual({
      kind: 'unborn',
      ref: 'refs/heads/main',
    });
    expect(
      unwrap(parse(nulTerminated(`# branch.oid ${OID_B}`, '# branch.head (detached)'))).head,
    ).toEqual({ kind: 'detached', oid: OID_B });
  });

  it('reads upstream, ahead/behind and the stash count', () => {
    const r = unwrap(
      parse(withHeaders('# branch.upstream origin/main', '# branch.ab +3 -1', '# stash 4')),
    );
    expect(r.upstream).toEqual({ ref: 'refs/remotes/origin/main', ahead: 3, behind: 1 });
    expect(r.stashCount).toBe(4);
  });

  it('omits the upstream when git reports no ahead/behind (gone upstream)', () => {
    expect(unwrap(parse(withHeaders('# branch.upstream origin/gone'))).upstream).toBeUndefined();
  });

  it('uses the remote list to tell remote-tracking from local upstreams', () => {
    const local = unwrap(
      parse(withHeaders('# branch.upstream feature/x', '# branch.ab +0 -0'), {
        remotes: ['origin'],
      }),
    );
    expect(local.upstream?.ref).toBe('refs/heads/feature/x');
    const remote = unwrap(
      parse(withHeaders('# branch.upstream my/remote/main', '# branch.ab +0 -0'), {
        remotes: ['origin', 'my/remote'],
      }),
    );
    expect(remote.upstream?.ref).toBe('refs/remotes/my/remote/main');
    const guessed = unwrap(parse(withHeaders('# branch.upstream main', '# branch.ab +0 -0')));
    expect(guessed.upstream?.ref).toBe('refs/heads/main');
  });

  it('ignores unknown headers (forward compatible)', () => {
    expect(unwrap(parse(withHeaders('# branch.future thing', '# lonely'))).entries).toEqual([]);
  });

  it('parses ordinary entries of every XY kind', () => {
    const r = unwrap(
      parse(
        withHeaders(
          ordinary('M.', 'staged.txt'),
          ordinary('.M', 'dir/with space.txt'),
          ordinary('A.', 'new.txt', 'N...', '000000 100644 100644'),
          ordinary('.D', 'gone.txt', 'N...', '100644 100644 000000'),
          ordinary('.T', 'link', 'N...', '100644 100644 120000'),
          ordinary('MM', 'both.txt'),
        ),
      ),
    );
    expect(r.entries.map((e) => [e.index, e.worktree, e.path])).toEqual([
      ['M', '.', 'staged.txt'],
      ['.', 'M', 'dir/with space.txt'],
      ['A', '.', 'new.txt'],
      ['.', 'D', 'gone.txt'],
      ['.', 'T', 'link'],
      ['M', 'M', 'both.txt'],
    ]);
    expect(r.entries[2]?.modes).toEqual({ head: '000000', index: '100644', worktree: '100644' });
    expect(r.entries[0]).toEqual({
      path: 'staged.txt',
      index: 'M',
      worktree: '.',
      modes: { head: '100644', index: '100644', worktree: '100644' },
      pathLossy: false,
    });
  });

  it('parses submodule fields', () => {
    const r = unwrap(
      parse(
        withHeaders(
          ordinary('.M', 'sub1', 'SC..', '160000 160000 160000'),
          ordinary('.M', 'sub2', 'S.MU', '160000 160000 160000'),
          ordinary('.M', 'sub3', 'S...', '160000 160000 160000'),
        ),
      ),
    );
    expect(r.entries.map((e) => e.submodule)).toEqual([
      { commitChanged: true, trackedChanges: false, untrackedChanges: false },
      { commitChanged: false, trackedChanges: true, untrackedChanges: true },
      { commitChanged: false, trackedChanges: false, untrackedChanges: false },
    ]);
  });

  it('parses renames and copies with their source path token', () => {
    const r = unwrap(
      parse(
        withHeaders(
          `2 R. N... 100644 100644 100644 ${OID_A} ${OID_A} R087 new name.txt`,
          'old name.txt',
          `2 C. N... 100644 100644 100644 ${OID_A} ${OID_A} C100 copy.txt`,
          'orig.txt',
        ),
      ),
    );
    expect(r.entries.map((e) => [e.index, e.path, e.origPath])).toEqual([
      ['R', 'new name.txt', 'old name.txt'],
      ['C', 'copy.txt', 'orig.txt'],
    ]);
  });

  it.each([
    ['DD', 'bothDeleted'],
    ['AU', 'addedByUs'],
    ['UD', 'deletedByThem'],
    ['UA', 'addedByThem'],
    ['DU', 'deletedByUs'],
    ['AA', 'bothAdded'],
    ['UU', 'bothModified'],
  ])('parses unmerged %s as %s', (xy, conflict) => {
    const [e] = unwrap(
      parse(
        withHeaders(
          `u ${xy} N... 100644 100755 100644 100644 ${OID_A} ${OID_B} ${OID_C} conflict file.txt`,
        ),
      ),
    ).entries;
    expect(e).toEqual({
      path: 'conflict file.txt',
      index: xy[0],
      worktree: xy[1],
      modes: { head: '100755', index: '100644', worktree: '100644' },
      conflict,
      pathLossy: false,
    });
  });

  it('parses untracked and ignored entries', () => {
    const r = unwrap(parse(withHeaders('? untracked file.txt', '! build/out.o', '? dir/')));
    expect(r.entries).toEqual([
      {
        path: 'untracked file.txt',
        index: '?',
        worktree: '?',
        modes: { head: '000000', index: '000000', worktree: '000000' },
        pathLossy: false,
      },
      {
        path: 'build/out.o',
        index: '!',
        worktree: '!',
        modes: { head: '000000', index: '000000', worktree: '000000' },
        pathLossy: false,
      },
      {
        path: 'dir',
        index: '?',
        worktree: '?',
        modes: { head: '000000', index: '000000', worktree: '000000' },
        pathLossy: false,
      },
    ]);
  });

  it('keeps paths with LF, TAB, quotes, backslashes and unicode verbatim (-z)', () => {
    const names = [
      'line\nbreak.txt',
      'tab\there',
      'say "hi"',
      'back\\slash',
      '日本語/ファイル.md',
      'emoji 😀',
    ];
    const r = unwrap(parse(withHeaders(...names.map((n) => ordinary('.M', n)))));
    expect(r.entries.map((e) => e.path)).toEqual(names);
  });

  it('flags paths that are not valid UTF-8', () => {
    const r = unwrap(
      parse(
        withHeaders(
          bytes('? bad', [0xff], '.txt'),
          bytes(`2 R. N... 100644 100644 100644 ${OID_A} ${OID_A} R100 good.txt`),
          bytes('old', [0xfe]),
        ),
      ),
    );
    expect(r.entries.map((e) => [e.path, e.pathLossy])).toEqual([
      ['bad�.txt', true],
      ['good.txt', true],
    ]);
  });

  it('truncates at maxEntries', () => {
    const r = unwrap(parse(withHeaders('? a', '? b', '? c'), { maxEntries: 2 }));
    expect(r.entries.map((e) => e.path)).toEqual(['a', 'b']);
    expect(r.truncated).toBe(true);
    expect(unwrap(parse(withHeaders('? a', '? b'), { maxEntries: 2 })).truncated).toBe(false);
  });

  it('echoes the untracked mode', () => {
    expect(unwrap(parse(withHeaders(), { untrackedMode: 'no' })).untrackedMode).toBe('no');
  });

  it('accepts output without a trailing NUL', () => {
    expect(unwrap(parse(bytes(withHeaders(), '? last')))).toMatchObject({
      entries: [{ path: 'last' }],
    });
  });

  describe('failures', () => {
    it.each<[string, Uint8Array, RegExp]>([
      ['missing branch headers', nulTerminated('? x'), /branch headers/],
      ['a missing branch.head', nulTerminated(`# branch.oid ${OID_A}`), /branch headers/],
      ['an empty token', bytes(withHeaders(), [0]), /empty entry/],
      ['an unknown entry kind', withHeaders('x foo'), /unknown entry/],
      ['an entry without a space', withHeaders('1'), /unknown entry/],
      ['an unknown XY', withHeaders(ordinary('ZZ', 'a')), /XY/],
      ['a one-letter XY', withHeaders(ordinary('M', 'a')), /XY|mode/],
      ['a bad submodule field', withHeaders(ordinary('.M', 'a', 'S?..')), /submodule/],
      ['a short submodule field', withHeaders(ordinary('.M', 'a', 'SC.')), /submodule|mode/],
      ['a submodule field without S', withHeaders(ordinary('.M', 'a', 'XC..')), /submodule/],
      ['a bad mode', withHeaders(ordinary('.M', 'a', 'N...', '100644 10064x 100644')), /mode/],
      ['a bad oid', withHeaders(`1 .M N... 100644 100644 100644 zz ${OID_B} a`), /object id/],
      ['too few fields', withHeaders('1 .M N... 100644'), /too few fields/],
      [
        'a rename without source',
        withHeaders(`2 R. N... 100644 100644 100644 ${OID_A} ${OID_A} R100 a`),
        /original path/,
      ],
      [
        'a bad rename score',
        withHeaders(`2 R. N... 100644 100644 100644 ${OID_A} ${OID_A} X100 a`, 'b'),
        /score/,
      ],
      ['an invalid path', withHeaders(ordinary('.M', '../escape')), /path/],
      [
        'an invalid rename source',
        withHeaders(`2 R. N... 100644 100644 100644 ${OID_A} ${OID_A} R100 a`, '/abs'),
        /path/,
      ],
      ['an invalid untracked path', withHeaders('? ../x'), /path/],
      ['a too short unmerged entry', withHeaders('u UU N... 100644'), /too few fields/],
      [
        'a non-conflict unmerged XY',
        withHeaders(`u MM N... 100644 100644 100644 100644 ${OID_A} ${OID_B} ${OID_C} f`),
        /unmerged/,
      ],
      [
        'an unknown unmerged XY',
        withHeaders(`u Q! N... 100644 100644 100644 100644 ${OID_A} ${OID_B} ${OID_C} f`),
        /XY/,
      ],
      [
        'a bad stage-1 mode',
        withHeaders(`u UU N... 1x0644 100644 100644 100644 ${OID_A} ${OID_B} ${OID_C} f`),
        /mode/,
      ],
      [
        'a bad stage mode',
        withHeaders(`u UU N... 100644 1x0644 100644 100644 ${OID_A} ${OID_B} ${OID_C} f`),
        /mode/,
      ],
      [
        'a bad unmerged submodule field',
        withHeaders(`u UU S??? 100644 100644 100644 100644 ${OID_A} ${OID_B} ${OID_C} f`),
        /submodule/,
      ],
      [
        'a bad unmerged oid',
        withHeaders(`u UU N... 100644 100644 100644 100644 ${OID_A} zz ${OID_C} f`),
        /object id/,
      ],
      [
        'an invalid unmerged path',
        withHeaders(`u UU N... 100644 100644 100644 100644 ${OID_A} ${OID_B} ${OID_C} /f`),
        /path/,
      ],
      ['a bad branch.ab', withHeaders('# branch.ab 3 1'), /branch.ab/],
      ['a bad stash header', withHeaders('# stash many'), /stash/],
      [
        'a bad detached oid',
        nulTerminated('# branch.oid nope', '# branch.head (detached)'),
        /object id/,
      ],
      ['a bad branch oid', nulTerminated('# branch.oid nope', '# branch.head main'), /object id/],
      [
        'a bad branch name',
        nulTerminated(`# branch.oid ${OID_A}`, '# branch.head a..b'),
        /ref name/,
      ],
      [
        'a bad upstream name',
        withHeaders('# branch.upstream a..b', '# branch.ab +0 -0'),
        /ref name/,
      ],
    ])('rejects %s', (_what, input, reason) => {
      expectParseError(parse(input), reason);
    });
  });
});
