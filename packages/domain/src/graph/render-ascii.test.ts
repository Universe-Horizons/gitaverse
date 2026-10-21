import { describe, expect, it } from 'vitest';

import { unsafeRefName, unsafeRepoPath, type Oid } from '../model/index.js';

import { commitsOf, frozenClock, oidFor, storeOf } from './__fixtures__/dag.js';

import { LaneLayout, renderAscii, type RowLabel, type SyntheticRow } from './index.js';

async function setup(spec: string) {
  const store = storeOf(commitsOf(spec));
  const r = await new LaneLayout(store, { compact: false }, frozenClock).extend(0, store.length);
  if (!r.ok) throw new Error('layout failed');
  return { store, rows: r.value };
}

describe('renderAscii', () => {
  it('renders an empty graph as a single newline', async () => {
    const { store, rows } = await setup('');
    expect(renderAscii(store, rows)).toBe('\n');
  });

  it('renders a detached HEAD, plain badges and only the laid-out rows', async () => {
    const { store, rows } = await setup('b: a\na:');
    const labels = new Map<Oid, readonly RowLabel[]>([
      [
        oidFor('b'),
        [
          { kind: 'head', name: 'HEAD', isHead: true, grouped: [], decorations: [{ kind: 'ci' }] },
          {
            kind: 'remoteBranch',
            ref: unsafeRefName('refs/remotes/origin/x'),
            name: 'origin/x',
            isHead: false,
            grouped: [],
            decorations: [],
          },
        ],
      ],
    ]);
    const out = renderAscii(store, rows, labels);
    expect(out.split('\n')[0]).toMatch(/^\* {2}[0-9a-f]{7} b \(HEAD \[ci\], origin\/x\)$/);
    // Rows beyond the layout are not drawn; their lines continue (":").
    const firstOnly = { ...rows, lane: rows.lane.subarray(0, 1), color: rows.color.subarray(0, 1) };
    expect(renderAscii(store, firstOnly).trimEnd().split('\n')).toEqual([
      expect.stringMatching(/^\* {2}[0-9a-f]{7} b$/),
      '|',
      ':',
    ]);
  });

  it('draws WIP rows without a loaded parent, operations and two stashes on one commit', async () => {
    const { store, rows } = await setup('b: a\na:');
    const synthetic: SyntheticRow[] = [
      {
        kind: 'wip',
        id: 'wip:/w',
        worktreePath: unsafeRepoPath('/w'),
        isMain: false,
        counts: { staged: 0, unstaged: 0, untracked: 0, conflicted: 2 },
        operation: 'rebase',
      },
      {
        kind: 'wip',
        id: 'wip:/v',
        worktreePath: unsafeRepoPath('/v'),
        isMain: false,
        parent: oidFor('elsewhere'),
      },
      {
        kind: 'stash',
        id: 's0',
        index: 0,
        oid: oidFor('s0'),
        parent: oidFor('a'),
        message: 'one',
        time: 0,
      },
      {
        kind: 'stash',
        id: 's1',
        index: 1,
        oid: oidFor('s1'),
        parent: oidFor('a'),
        message: 'two',
        time: 0,
      },
    ];
    const lines = renderAscii(store, rows, undefined, synthetic).trimEnd().split('\n');
    expect(lines[0]).toBe('+  WIP /w (0 staged, 0 unstaged, 0 untracked, 2 conflicted) [rebase]');
    expect(lines[1]).toBe('+  WIP /v (status pending)');
    expect(lines.slice(-2)).toEqual([' s  stash@{0}: one', ' s  stash@{1}: two']);
  });
});
