import { describe, expect, it } from 'vitest';

import { unsafeRefName, type HeadState, type Ref, type RefName } from '../model/index.js';

import { oidFor } from './__fixtures__/dag.js';

import {
  RefVisibility,
  noGraphFilters,
  refTarget,
  resolveGraphQuery,
  targetBranchCandidates,
  type GraphFilters,
} from './index.js';

const r = (s: string): RefName => unsafeRefName(s);

function ref(name: string, target: string, extra: Partial<Ref> = {}): Ref {
  return { name: r(name), oid: oidFor(target), objectType: 'commit', isHead: false, ...extra };
}

const refs: readonly Ref[] = [
  ref('refs/heads/main', 'M', { upstream: r('refs/remotes/origin/main') }),
  ref('refs/heads/feature', 'F', { isHead: true, upstream: r('refs/remotes/origin/feature') }),
  ref('refs/heads/old', 'O'),
  ref('refs/remotes/origin/main', 'OM'),
  ref('refs/remotes/origin/feature', 'OF'),
  ref('refs/remotes/origin/HEAD', 'OM'),
  ref('refs/remotes/fork/x', 'X'),
  ref('refs/tags/v1', 'T1obj', { objectType: 'tag', peeled: oidFor('T1') }),
  ref('refs/tags/light', 'M'),
  ref('refs/tags/tree-tag', 'TREE', { objectType: 'tree' }),
  ref('refs/stash', 'S'),
  ref('refs/notes/commits', 'N'),
  ref('refs/git-averse/undo', 'U'),
];
const head: HeadState = { kind: 'branch', ref: r('refs/heads/feature'), oid: oidFor('F') };

const tips = (f: GraphFilters, h: HeadState = head): string[] =>
  resolveGraphQuery(f, refs, h, 'topo').include.map(String);

const o = (...names: string[]): string[] => names.map((n) => oidFor(n));

describe('resolveGraphQuery', () => {
  it('walks HEAD and every branch, remote branch and tag by default', () => {
    const q = resolveGraphQuery(noGraphFilters, refs, head, 'topo');
    expect(q.include.map(String)).toEqual(o('F', 'M', 'O', 'OM', 'OF', 'X', 'T1'));
    expect(q).toEqual({ include: q.include, exclude: [], order: 'topo' });
  });

  it('passes order, limit, first-parent and authors through', () => {
    const q = resolveGraphQuery(
      { ...noGraphFilters, firstParent: true, authors: ['ada', '  ', 'bob@x'] },
      refs,
      head,
      'date',
      2000,
    );
    expect(q.order).toBe('date');
    expect(q.limit).toBe(2000);
    expect(q.firstParent).toBe(true);
    expect(q.authors).toEqual(['ada', 'bob@x']);
    const plain = resolveGraphQuery(
      { ...noGraphFilters, authors: [' '], firstParent: false },
      refs,
      head,
      'topo',
    );
    expect('authors' in plain || 'firstParent' in plain || 'limit' in plain).toBe(false);
  });

  it('hides refs, remotes and tags', () => {
    expect(tips({ hidden: [r('refs/heads/old'), r('refs/tags/v1')], soloed: [] })).toEqual(
      o('F', 'M', 'OM', 'OF', 'X'),
    );
    expect(tips({ hidden: [], soloed: [], hideRemotes: true })).toEqual(o('F', 'M', 'O', 'T1'));
    expect(tips({ hidden: [], soloed: [], hideTags: true })).toEqual(
      o('F', 'M', 'O', 'OM', 'OF', 'X'),
    );
    // Hiding the checked-out branch still walks HEAD.
    expect(
      tips({ hidden: [r('refs/heads/feature')], soloed: [], hideRemotes: true, hideTags: true }),
    ).toEqual(o('F', 'M', 'O'));
  });

  it('solo shows only the soloed refs, overriding hide rules', () => {
    expect(tips({ hidden: [], soloed: [r('refs/heads/main')] })).toEqual(o('M'));
    expect(
      tips({
        hidden: [r('refs/remotes/fork/x')],
        soloed: [r('refs/remotes/fork/x'), r('refs/heads/feature')],
        hideRemotes: true,
      }),
    ).toEqual(o('F', 'X'));
    // solo wins over Focus HEAD
    expect(tips({ hidden: [], soloed: [r('refs/heads/old')], smart: true })).toEqual(o('O'));
    // soloing something that does not exist gives an empty walk (never "HEAD")
    expect(tips({ hidden: [], soloed: [r('refs/heads/gone')] })).toEqual([]);
  });

  it('Focus HEAD keeps HEAD, the target branch and their upstreams', () => {
    expect(tips({ hidden: [], soloed: [], smart: true })).toEqual(o('F', 'M', 'OM', 'OF'));
    // hide still applies inside the Focus HEAD set
    expect(tips({ hidden: [r('refs/remotes/origin/main')], soloed: [], smart: true })).toEqual(
      o('F', 'M', 'OF'),
    );
    // detached HEAD: only the target branch and its upstream, plus the HEAD commit
    const detached: HeadState = { kind: 'detached', oid: oidFor('D') };
    expect(tips({ hidden: [], soloed: [], smart: true }, detached)).toEqual(o('D', 'M', 'OM'));
    // no conventional target branch: only the HEAD side
    const noMain = refs.filter((x) => x.name !== 'refs/heads/main');
    const q = resolveGraphQuery({ hidden: [], soloed: [], smart: true }, noMain, head, 'topo');
    expect(q.include.map(String)).toEqual(o('F', 'OF'));
    expect(targetBranchCandidates.map(String)).toEqual([
      'refs/heads/main',
      'refs/heads/master',
      'refs/heads/trunk',
      'refs/heads/develop',
    ]);
  });

  it('falls back to master when there is no main', () => {
    const repoRefs = [
      ref('refs/heads/master', 'MA'),
      ref('refs/heads/topic', 'TO', { isHead: true }),
    ];
    const q = resolveGraphQuery(
      { hidden: [], soloed: [], smart: true },
      repoRefs,
      { kind: 'branch', ref: r('refs/heads/topic'), oid: oidFor('TO') },
      'topo',
    );
    expect(q.include.map(String)).toEqual(o('TO', 'MA'));
  });

  it('uses the isHead flag when the head state has no ref', () => {
    const q = resolveGraphQuery(
      { hidden: [], soloed: [], smart: true },
      refs,
      { kind: 'branch', oid: oidFor('F') },
      'topo',
    );
    expect(q.include.map(String)).toEqual(o('F', 'M', 'OM', 'OF'));
    const none = resolveGraphQuery(
      { hidden: [], soloed: [], smart: true },
      refs.filter((x) => !x.isHead),
      { kind: 'branch' },
      'topo',
    );
    expect(none.include.map(String)).toEqual(o('M', 'OM'));
  });

  it('an unborn HEAD contributes nothing; an empty repository has no tips', () => {
    expect(
      resolveGraphQuery(noGraphFilters, [], { kind: 'unborn', ref: r('refs/heads/main') }, 'topo')
        .include,
    ).toEqual([]);
  });

  it('refTarget peels annotated tags', () => {
    expect(refTarget(ref('refs/tags/a', 'obj', { peeled: oidFor('c') }))).toBe(oidFor('c'));
    expect(refTarget(ref('refs/heads/a', 'c'))).toBe(oidFor('c'));
  });
});

describe('RefVisibility', () => {
  it('all() shows every label ref and nothing else', () => {
    const v = RefVisibility.all();
    expect(v.includeHead).toBe(true);
    expect(refs.filter((x) => v.isVisible(x)).map((x) => x.name)).toEqual([
      'refs/heads/main',
      'refs/heads/feature',
      'refs/heads/old',
      'refs/remotes/origin/main',
      'refs/remotes/origin/feature',
      'refs/remotes/fork/x',
      'refs/tags/v1',
      'refs/tags/light',
      'refs/tags/tree-tag',
    ]);
  });

  it('includeHead follows the solo list', () => {
    expect(
      RefVisibility.fromFilters({ hidden: [], soloed: [r('refs/heads/main')] }, refs, head)
        .includeHead,
    ).toBe(false);
    expect(
      RefVisibility.fromFilters({ hidden: [], soloed: [r('refs/heads/feature')] }, refs, head)
        .includeHead,
    ).toBe(true);
    const detached: HeadState = { kind: 'detached', oid: oidFor('D') };
    expect(
      RefVisibility.fromFilters({ hidden: [], soloed: [r('refs/heads/main')] }, refs, detached)
        .includeHead,
    ).toBe(false);
  });
});
