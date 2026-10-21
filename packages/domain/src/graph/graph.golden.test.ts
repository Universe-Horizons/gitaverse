/**
 * ASCII golden renderings of the lane layout (F-001, F-002, F-004, F-011, F-014, F-016).
 * Re-record with `npx vitest run --project domain -u packages/domain/src/graph`.
 */
import { describe, expect, it } from 'vitest';

import {
  unsafeRefName,
  unsafeRepoPath,
  type HeadState,
  type Ref,
  type WorkingTreeStatus,
} from '../model/index.js';

import { commitsOf, frozenClock, oidFor, storeOf, type TestCommit } from './__fixtures__/dag.js';

import {
  LaneLayout,
  RefDecorator,
  RefVisibility,
  SyntheticRows,
  renderAscii,
  type LaneLayoutOptions,
  type RowLabel,
  type SyntheticRow,
} from './index.js';

async function render(
  commits: readonly TestCommit[],
  opts: LaneLayoutOptions = { compact: false },
  labels?: Map<ReturnType<typeof oidFor>, readonly RowLabel[]>,
  synthetic?: readonly SyntheticRow[],
): Promise<string> {
  const store = storeOf(commits);
  const layout = new LaneLayout(store, opts, frozenClock);
  const rows = await layout.extend(0, store.length);
  if (!rows.ok) throw new Error(rows.error.message.fallback);
  return renderAscii(store, rows.value, labels, synthetic);
}

const golden = (name: string): string => `./__golden__/${name}.txt`;

const linear = commitsOf(`
  d: c
  c: b
  b: a
  a:
`);

const merge = commitsOf(`
  m: c f
  f: e
  c: b
  e: b
  b: a
  a:
`);

const octopus = commitsOf(`
  o: a1 b1 c1 d1
  d1: base
  c1: base
  b1: base
  a1: base
  base:
`);

const crissCross = commitsOf(`
  top: m1 m2
  m2: b a
  m1: a b
  b: root
  a: root
  root:
`);

const orphan = commitsOf(`
  gh2: gh1
  m2: m1
  gh1:
  m1: m0
  m0:
`);

// A long-lived branch forked early; another branch merged back; main pinned.
const branchy = commitsOf(`
  f3: f2
  m4: m3 g2
  g2: g1
  f2: f1
  m3: m2
  g1: m2
  f1: m1
  m2: m1
  m1: m0
  m0:
`);

// The y line ends (orphan root) while z, right of it, continues: a gap only compact closes.
const gaps = commitsOf(`
  x2: x1
  y2: y1
  z2: z1
  y1:
  x1: x0
  z1: x0
  x0:
`);

function ref(name: string, target: string, extra: Partial<Ref> = {}): Ref {
  return {
    name: unsafeRefName(name),
    oid: oidFor(target),
    objectType: 'commit',
    isHead: false,
    ...extra,
  };
}

describe('ASCII goldens', () => {
  it('linear history', async () => {
    await expect(await render(linear)).toMatchFileSnapshot(golden('linear'));
  });

  it('merge of a feature branch', async () => {
    await expect(await render(merge)).toMatchFileSnapshot(golden('merge'));
  });

  it('octopus merge', async () => {
    await expect(await render(octopus)).toMatchFileSnapshot(golden('octopus'));
  });

  it('criss-cross merges', async () => {
    await expect(await render(crissCross)).toMatchFileSnapshot(golden('criss-cross'));
  });

  it('orphan branches (two roots)', async () => {
    await expect(await render(orphan)).toMatchFileSnapshot(golden('orphan'));
  });

  it('branchy history, non-compact', async () => {
    await expect(await render(branchy)).toMatchFileSnapshot(golden('branchy'));
  });

  it('branchy history, compact', async () => {
    await expect(await render(branchy, { compact: true })).toMatchFileSnapshot(
      golden('branchy-compact'),
    );
  });

  it('branchy history with the g branch pinned left', async () => {
    const out = await render(branchy, { compact: false, pinnedBranchTip: oidFor('g2') });
    await expect(out).toMatchFileSnapshot(golden('branchy-pinned'));
  });

  it('pinned and compact together', async () => {
    const out = await render(gaps, { compact: true, pinnedBranchTip: oidFor('z2') });
    await expect(out).toMatchFileSnapshot(golden('branchy-pinned-compact'));
  });

  it('a gap left by a finished line, non-compact', async () => {
    await expect(await render(gaps)).toMatchFileSnapshot(golden('gaps'));
  });

  it('a gap left by a finished line, compact', async () => {
    await expect(await render(gaps, { compact: true })).toMatchFileSnapshot(golden('gaps-compact'));
  });

  it('orphan branches, compact', async () => {
    await expect(await render(orphan, { compact: true })).toMatchFileSnapshot(
      golden('orphan-compact'),
    );
  });

  it('partial load: lines to parents that are not loaded', async () => {
    const out = await render(merge.slice(0, 3));
    await expect(out).toMatchFileSnapshot(golden('partial'));
  });

  it('ref labels with grouping and decorations', async () => {
    const refs: Ref[] = [
      ref('refs/heads/main', 'm', {
        isHead: true,
        upstream: unsafeRefName('refs/remotes/origin/main'),
      }),
      ref('refs/remotes/origin/main', 'm'),
      ref('refs/heads/feature', 'f'),
      ref('refs/remotes/origin/feature', 'e'),
      ref('refs/tags/v1.0', 'b', {
        objectType: 'tag',
        oid: oidFor('tag-object'),
        peeled: oidFor('b'),
      }),
      ref('refs/tags/v0.9', 'a'),
    ];
    const head: HeadState = {
      kind: 'branch',
      ref: unsafeRefName('refs/heads/main'),
      oid: oidFor('m'),
    };
    const decorator = new RefDecorator([
      {
        decorationsFor: (r) =>
          r.name === 'refs/heads/feature' ? [{ kind: 'pr', text: '#42' }] : [],
      },
    ]);
    const labels = decorator.decorate(refs, head, RefVisibility.all());
    await expect(await render(merge, { compact: false }, labels)).toMatchFileSnapshot(
      golden('labels'),
    );
  });

  it('WIP rows per worktree and stash rows', async () => {
    const status: WorkingTreeStatus = {
      head: { kind: 'branch', ref: unsafeRefName('refs/heads/main'), oid: oidFor('m') },
      entries: [
        {
          path: 'a.txt' as never,
          index: 'M',
          worktree: 'M',
          modes: { head: '100644', index: '100644', worktree: '100644' },
          pathLossy: false,
        },
        {
          path: 'new file.txt' as never,
          index: '?',
          worktree: '?',
          modes: { head: '000000', index: '000000', worktree: '100644' },
          pathLossy: false,
        },
      ],
      operation: { kind: 'none' },
      untrackedMode: 'normal',
      truncated: false,
    };
    const wip = SyntheticRows.wip([
      {
        worktree: {
          path: unsafeRepoPath('/repo'),
          head: oidFor('m'),
          branch: unsafeRefName('refs/heads/main'),
          isBare: false,
          isDetached: false,
          isMain: true,
        },
        status,
      },
      {
        worktree: {
          path: unsafeRepoPath('/repo-wt/feature work'),
          head: oidFor('f'),
          branch: unsafeRefName('refs/heads/feature'),
          isBare: false,
          isDetached: false,
          isMain: false,
        },
      },
    ]);
    const stashes = SyntheticRows.stashes([
      {
        index: 1,
        oid: oidFor('s1'),
        baseOid: oidFor('b'),
        indexOid: oidFor('s1i'),
        message: 'On main: older',
        time: 1,
      },
      {
        index: 0,
        oid: oidFor('s0'),
        baseOid: oidFor('c'),
        indexOid: oidFor('s0i'),
        message: 'WIP on main: c',
        time: 2,
      },
      {
        index: 2,
        oid: oidFor('s2'),
        baseOid: oidFor('not-loaded'),
        indexOid: oidFor('s2i'),
        message: 'On old: ancient',
        time: 0,
      },
    ]);
    const out = await render(merge, { compact: false }, undefined, [...wip, ...stashes]);
    await expect(out).toMatchFileSnapshot(golden('wip-and-stash'));
  });
});
