import { describe, expect, it } from 'vitest';

import { region, unwrap } from './__fixtures__/build.js';

import { parseConflicts, parseSideLabel, sideLabels } from './index.js';

describe('parseSideLabel', () => {
  it.each([
    [undefined, { kind: 'none' }],
    ['HEAD', { kind: 'head', ref: 'HEAD', raw: 'HEAD', display: 'HEAD' }],
    [
      'feature/login',
      { kind: 'ref', ref: 'feature/login', raw: 'feature/login', display: 'feature/login' },
    ],
    [
      'feature/ünï',
      { kind: 'ref', ref: 'feature/ünï', raw: 'feature/ünï', display: 'feature/ünï' },
    ],
    [
      'HEAD:a.txt',
      { kind: 'head', ref: 'HEAD', raw: 'HEAD:a.txt', path: 'a.txt', display: 'HEAD' },
    ],
    [
      'theirs:dir/b c.txt',
      {
        kind: 'ref',
        ref: 'theirs',
        raw: 'theirs:dir/b c.txt',
        path: 'dir/b c.txt',
        display: 'theirs',
      },
    ],
    ['44ba70e', { kind: 'commit', commit: '44ba70e', raw: '44ba70e', display: '44ba70e' }],
    [
      '9618a65:a.txt',
      {
        kind: 'commit',
        commit: '9618a65',
        raw: '9618a65:a.txt',
        path: 'a.txt',
        display: '9618a65',
      },
    ],
    [
      '181d28f (feat)',
      {
        kind: 'commit',
        raw: '181d28f (feat)',
        commit: '181d28f',
        subject: 'feat',
        display: '181d28f (feat)',
      },
    ],
    [
      '181d28f (fix: a (b) c):b.txt',
      {
        kind: 'commit',
        raw: '181d28f (fix: a (b) c):b.txt',
        commit: '181d28f',
        subject: 'fix: a (b) c',
        path: 'b.txt',
        display: '181d28f (fix: a (b) c)',
      },
    ],
    [
      'parent of 181d28f (feat)',
      {
        kind: 'parent-of',
        raw: 'parent of 181d28f (feat)',
        commit: '181d28f',
        subject: 'feat',
        display: 'parent of 181d28f (feat)',
      },
    ],
    [
      'merged common ancestors',
      { kind: 'other', raw: 'merged common ancestors', display: 'merged common ancestors' },
    ],
    ['Updated upstream', { kind: 'other', raw: 'Updated upstream', display: 'Updated upstream' }],
    ['Stashed changes', { kind: 'other', raw: 'Stashed changes', display: 'Stashed changes' }],
    ['', { kind: 'other', raw: '' }],
  ] as const)('%j', (raw, expected) => {
    expect(parseSideLabel(raw)).toEqual(expected);
  });

  it('strips a known path exactly, even when it contains spaces, colons or parentheses', () => {
    expect(parseSideLabel('181d28f (subject):we:ird (x).txt', ['we:ird (x).txt'])).toEqual({
      kind: 'commit',
      raw: '181d28f (subject):we:ird (x).txt',
      commit: '181d28f',
      subject: 'subject',
      path: 'we:ird (x).txt',
      display: '181d28f (subject)',
    });
    expect(parseSideLabel('Stashed changes:a b.txt', ['a b.txt'])).toEqual({
      kind: 'other',
      raw: 'Stashed changes:a b.txt',
      path: 'a b.txt',
      display: 'Stashed changes',
    });
    expect(parseSideLabel('HEAD:sub/a.txt', ['a.txt', 'sub/a.txt'])).toMatchObject({
      path: 'sub/a.txt',
      ref: 'HEAD',
    });
    expect(parseSideLabel(':a.txt', ['a.txt'])).toEqual({
      kind: 'other',
      raw: ':a.txt',
      display: ':a.txt',
    });
  });

  it('ignores known paths that are not a suffix, empty or the whole label', () => {
    expect(parseSideLabel('HEAD', ['', 'HEAD', 'other.txt'])).toEqual({
      kind: 'head',
      ref: 'HEAD',
      raw: 'HEAD',
      display: 'HEAD',
    });
  });
});

describe('sideLabels', () => {
  const diff3 = unwrap(
    parseConflicts(
      region({
        ours: ['o'],
        base: ['b'],
        theirs: ['t'],
        oursLabel: 'HEAD',
        baseLabel: '44ba70e',
        theirsLabel: 'feature',
      }) +
        region({
          ours: ['o'],
          base: ['b'],
          theirs: ['t'],
          oursLabel: 'HEAD',
          baseLabel: '44ba70e',
          theirsLabel: 'feature',
        }),
    ),
  );

  it('reads labels from the markers', () => {
    expect(sideLabels(diff3)).toEqual({
      ours: { kind: 'head', ref: 'HEAD', raw: 'HEAD', display: 'HEAD' },
      base: { kind: 'commit', commit: '44ba70e', raw: '44ba70e', display: '44ba70e' },
      theirs: { kind: 'ref', ref: 'feature', raw: 'feature', display: 'feature' },
    });
  });

  it('shows branch names from hints (F-091)', () => {
    const l = sideLabels(diff3, { oursBranch: 'main', theirsBranch: 'feature/login' });
    expect(l.ours).toMatchObject({ kind: 'head', raw: 'HEAD', display: 'main' });
    expect(l.theirs).toMatchObject({ kind: 'ref', raw: 'feature', display: 'feature/login' });
    expect(sideLabels(diff3, { oursBranch: '' }).ours.display).toBe('HEAD');
  });

  it('has no base for a merge-style file and falls back to hints for bare markers', () => {
    const f = unwrap(parseConflicts('<<<<<<<\na\n=======\nb\n>>>>>>>\n'));
    expect(sideLabels(f)).toEqual({ ours: { kind: 'none' }, theirs: { kind: 'none' } });
    expect(sideLabels(f, { oursBranch: 'main', theirsBranch: 'topic' })).toEqual({
      ours: { kind: 'none', display: 'main' },
      theirs: { kind: 'none', display: 'topic' },
    });
  });

  it('takes the first region that carries each label', () => {
    const f = unwrap(
      parseConflicts(
        '<<<<<<<\na\n|||||||\nb\n=======\nc\n>>>>>>>\n' +
          region({
            ours: ['x'],
            base: ['y'],
            theirs: ['z'],
            oursLabel: 'HEAD:p',
            baseLabel: 'B',
            theirsLabel: 'T',
          }),
      ),
    );
    const l = sideLabels(f, { paths: ['p'] });
    expect(l.ours).toMatchObject({ raw: 'HEAD:p', path: 'p' });
    expect(l.base).toMatchObject({ raw: 'B' });
    expect(l.theirs).toMatchObject({ raw: 'T' });
  });

  it('labels a file without regions as unknown', () => {
    expect(sideLabels(unwrap(parseConflicts('x\n')))).toEqual({
      ours: { kind: 'none' },
      theirs: { kind: 'none' },
    });
  });
});
