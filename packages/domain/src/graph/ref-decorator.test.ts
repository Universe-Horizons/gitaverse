import { describe, expect, it } from 'vitest';

import { unsafeRefName, type HeadState, type Ref, type RefName } from '../model/index.js';

import { oidFor } from './__fixtures__/dag.js';

import { RefDecorator, RefVisibility, type DecorationProvider } from './index.js';

const r = (s: string): RefName => unsafeRefName(s);

function ref(name: string, target: string, extra: Partial<Ref> = {}): Ref {
  return { name: r(name), oid: oidFor(target), objectType: 'commit', isHead: false, ...extra };
}

const head: HeadState = { kind: 'branch', ref: r('refs/heads/main'), oid: oidFor('A') };

describe('RefDecorator', () => {
  it('labels refs by commit, ordered HEAD branch, branches, remotes, tags', () => {
    const refs = [
      ref('refs/tags/v2', 'A'),
      ref('refs/remotes/upstream/zeta', 'A'),
      ref('refs/heads/zz', 'A'),
      ref('refs/heads/main', 'A', { isHead: true }),
      ref('refs/heads/aa', 'A'),
      ref('refs/tags/v1', 'A'),
    ];
    const labels = new RefDecorator([]).decorate(refs, head, RefVisibility.all());
    expect(labels.get(oidFor('A'))?.map((l) => [l.kind, l.name, l.isHead])).toEqual([
      ['branch', 'main', true],
      ['branch', 'aa', false],
      ['branch', 'zz', false],
      ['remoteBranch', 'upstream/zeta', false],
      ['tag', 'v1', false],
      ['tag', 'v2', false],
    ]);
  });

  it('folds a same-commit upstream (or same-named remote) into the local branch', () => {
    const refs = [
      ref('refs/heads/main', 'A', { upstream: r('refs/remotes/origin/trunk') }),
      ref('refs/remotes/origin/trunk', 'A'),
      ref('refs/remotes/fork/main', 'A'),
      ref('refs/heads/dev', 'B'),
      ref('refs/remotes/origin/dev', 'C'), // different commit: own label
      ref('refs/remotes/origin/feature/x', 'A'), // no matching local branch
    ];
    const labels = new RefDecorator([]).decorate(refs, head, RefVisibility.all());
    const atA = labels.get(oidFor('A')) ?? [];
    expect(atA.map((l) => l.name)).toEqual(['main', 'origin/feature/x']);
    expect(atA[0]?.grouped).toEqual(['refs/remotes/fork/main', 'refs/remotes/origin/trunk']);
    expect(labels.get(oidFor('C'))?.map((l) => l.name)).toEqual(['origin/dev']);
  });

  it('labels a detached HEAD and peels annotated tags', () => {
    const detached: HeadState = { kind: 'detached', oid: oidFor('D') };
    const refs = [
      ref('refs/tags/release', 'tagobj', { objectType: 'tag', peeled: oidFor('D') }),
      ref('refs/heads/main', 'A', { isHead: false }),
    ];
    const labels = new RefDecorator([]).decorate(refs, detached, RefVisibility.all());
    expect(labels.get(oidFor('D'))?.map((l) => [l.kind, l.name, l.isHead, l.ref])).toEqual([
      ['head', 'HEAD', true, undefined],
      ['tag', 'release', false, 'refs/tags/release'],
    ]);
    expect(labels.get(oidFor('A'))?.[0]?.isHead).toBe(false);
    expect(labels.has(oidFor('tagobj'))).toBe(false);
  });

  it('skips stash, notes, internal and hidden refs, and remote HEAD symrefs', () => {
    const refs = [
      ref('refs/stash', 'S'),
      ref('refs/notes/commits', 'N'),
      ref('refs/git-averse/undo', 'U'),
      ref('refs/bisect/bad', 'B'),
      ref('refs/remotes/origin/HEAD', 'A'),
      ref('refs/heads/secret', 'A'),
      ref('refs/heads/main', 'A'),
    ];
    const visibility = RefVisibility.fromFilters(
      { hidden: [r('refs/heads/secret')], soloed: [] },
      refs,
      head,
    );
    const labels = new RefDecorator([]).decorate(refs, head, visibility);
    expect([...labels.keys()]).toEqual([oidFor('A')]);
    expect(labels.get(oidFor('A'))?.map((l) => l.name)).toEqual(['main']);
  });

  it('a remote branch is not folded into a hidden local branch', () => {
    const refs = [
      ref('refs/heads/main', 'A', { upstream: r('refs/remotes/origin/main') }),
      ref('refs/remotes/origin/main', 'A'),
    ];
    const visibility = RefVisibility.fromFilters(
      { hidden: [r('refs/heads/main')], soloed: [] },
      refs,
      head,
    );
    const labels = new RefDecorator([]).decorate(refs, head, visibility);
    expect(labels.get(oidFor('A'))?.map((l) => [l.name, l.grouped])).toEqual([['origin/main', []]]);
  });

  it('collects decorations from every provider in order (plug-in point)', () => {
    const worktrees: DecorationProvider = {
      decorationsFor: (x) =>
        x.worktreePath === undefined ? [] : [{ kind: 'worktree', text: x.worktreePath }],
    };
    const prs: DecorationProvider = {
      decorationsFor: (x) =>
        x.name === 'refs/heads/feature'
          ? [
              { kind: 'pr', text: '#7', data: { state: 'open', draft: false } },
              { kind: 'ci', data: { status: 'green' } },
            ]
          : [],
    };
    const refs = [
      ref('refs/heads/feature', 'F', { worktreePath: '/wt/feature dir' }),
      ref('refs/heads/main', 'A'),
    ];
    const labels = new RefDecorator([worktrees, prs]).decorate(refs, head, RefVisibility.all());
    expect(labels.get(oidFor('F'))?.[0]?.decorations).toEqual([
      { kind: 'worktree', text: '/wt/feature dir' },
      { kind: 'pr', text: '#7', data: { state: 'open', draft: false } },
      { kind: 'ci', data: { status: 'green' } },
    ]);
    expect(labels.get(oidFor('A'))?.[0]?.decorations).toEqual([]);
  });

  it('hides the detached HEAD label when a solo list excludes HEAD', () => {
    const detached: HeadState = { kind: 'detached', oid: oidFor('D') };
    const refs = [ref('refs/heads/main', 'A')];
    const vis = RefVisibility.fromFilters(
      { hidden: [], soloed: [r('refs/heads/main')] },
      refs,
      detached,
    );
    const labels = new RefDecorator([]).decorate(refs, detached, vis);
    expect(labels.has(oidFor('D'))).toBe(false);
    expect(labels.get(oidFor('A'))?.length).toBe(1);
  });

  it('handles a remote ref without a branch part', () => {
    const refs = [ref('refs/heads/foo', 'A'), ref('refs/remotes/foo', 'A')];
    const labels = new RefDecorator([]).decorate(refs, head, RefVisibility.all());
    expect(labels.get(oidFor('A'))?.map((l) => [l.name, l.grouped])).toEqual([
      ['foo', ['refs/remotes/foo']],
    ]);
  });

  it('marks the branch HEAD points at even without the isHead flag', () => {
    const labels = new RefDecorator([]).decorate(
      [ref('refs/heads/main', 'A')],
      head,
      RefVisibility.all(),
    );
    expect(labels.get(oidFor('A'))?.[0]?.isHead).toBe(true);
  });
});
