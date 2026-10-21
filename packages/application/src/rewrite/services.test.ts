/**
 * The rewrite services on the in-memory model with a recording executor: parameter mapping of
 * every command, the read operations (merge analysis, plans, graph edits, conflict model,
 * banner, conflict prevention, gitflow) and their error paths.
 */
import { describe, expect, it } from 'vitest';

import { Resolve, parseConflicts } from '@git-averse/domain';
import { ok, type Result } from '@git-averse/kernel';
import { FakeClock, InMemoryFileSystem } from '@git-averse/testing';

import type { CommandExecutor, CommandResult } from '../commands/index.js';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { FakeRepo, brand, fakeError, fakePorts } from './__fixtures__/fake-repo.js';
import type { ConflictEntry, SequencerState } from './ports.js';

import {
  ConflictPreventionService,
  ConflictService,
  CherryPickService,
  GitflowService,
  MergeService,
  OperationStateService,
  RebasePlan,
  RebaseService,
  SquashMergeService,
  bannerOf,
  createRewriteServices,
  matchTargets,
  sameBanner,
  type OperationBanner,
  type PreventionReport,
} from './index.js';

interface Run {
  readonly type: string;
  readonly params: unknown;
}

/** An executor that records what it is asked to run and answers `answer`. */
function recorder(answer: Result<CommandResult> = ok({ opId: 'op', value: {}, warnings: [] })) {
  const runs: Run[] = [];
  const executor = {
    run: (_session: unknown, spec: Run) => {
      runs.push({ type: spec.type, params: spec.params });
      return Promise.resolve(answer);
    },
  };
  // Only `run` is used by the services.
  return { runs, executor: executor as unknown as CommandExecutor };
}

/** main: a ← b ← c (HEAD); feature: a ← f. */
function linear(): FakeRepo {
  const r = new FakeRepo();
  r.commit('a', [], 'A');
  r.commit('b', ['a'], 'B');
  r.commit('c', ['b'], 'C');
  r.commit('f', ['a'], 'F');
  r.moveHead(r.oid('c'));
  r.refs.set('refs/heads/feature', r.oid('f'));
  return r;
}

const entry = (path: string, type: ConflictEntry['type'] = 'file'): ConflictEntry => ({
  path: path as ConflictEntry['path'],
  pathLossy: false,
  kind: 'bothModified',
  type,
});

describe('MergeService', () => {
  it('maps merge, fast-forward, continue and abort to commands', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new MergeService({ executor });
    const session = r.session();
    expectOk(await s.merge(session, 'feature'));
    expectOk(
      await s.merge(session, 'feature', {
        ff: 'no',
        message: 'M',
        allowUnrelatedHistories: true,
        noVerify: true,
      }),
    );
    expectOk(await s.fastForward(session, 'main'));
    expectOk(await s.fastForward(session, 'main', { branch: 'x' }));
    expectOk(await s.continue(session));
    expectOk(await s.abort(session));
    expect(runs).toEqual([
      {
        type: 'merge',
        params: { source: 'feature', ff: 'auto', allowUnrelatedHistories: false, noVerify: false },
      },
      {
        type: 'merge',
        params: {
          source: 'feature',
          ff: 'no',
          message: 'M',
          allowUnrelatedHistories: true,
          noVerify: true,
        },
      },
      { type: 'merge.fastForward', params: { target: 'main' } },
      { type: 'merge.fastForward', params: { target: 'main', branch: 'x' } },
      { type: 'rewrite.continue', params: { expect: 'merge' } },
      { type: 'rewrite.abort', params: { expect: 'merge' } },
    ]);
  });

  it('analyzes: up to date, fast-forward, a preview, unrelated histories', async () => {
    const r = linear();
    r.commit('other', [], 'O');
    r.refs.set('refs/heads/other', r.oid('other'));
    const previews: unknown[] = [];
    const ports = fakePorts({
      merge: {
        preview: (_repo, base, ours, theirs) => {
          previews.push([base, ours, theirs]);
          return Promise.resolve(
            ok({ tree: brand.oid('e'.repeat(40)), clean: true, conflicts: [], messages: [] }),
          );
        },
      },
    });
    const s = new MergeService({ executor: recorder().executor, ports });
    const session = r.session();
    const up = expectOk(await s.analyze(session, r.oid('b')));
    expect(up).toEqual({
      ours: r.oid('c'),
      theirs: r.oid('b'),
      mergeBase: r.oid('b'),
      upToDate: true,
      fastForward: false,
    });
    const ff = expectOk(await s.analyze(session, 'main', { ours: 'feature~0'.replace('~0', '') }));
    expect(ff.fastForward).toBe(false);
    const ff2 = expectOk(await s.analyze(session, 'main', { ours: r.oid('a') }));
    expect(ff2.fastForward).toBe(true);
    expect(ff2.preview?.clean).toBe(true);
    const diverged = expectOk(await s.analyze(session, 'feature'));
    expect(diverged.preview?.tree).toBe('e'.repeat(40));
    expect(previews.at(-1)).toEqual([null, r.oid('c'), r.oid('f')]);
    const unrelated = expectOk(await s.analyze(session, 'other'));
    expect(unrelated.mergeBase).toBeNull();
    expect(unrelated.preview).toBeUndefined();
  });

  it('analyze reports bad input and engine failures', async () => {
    const r = linear();
    const s = new MergeService({ executor: recorder().executor, ports: fakePorts() });
    const session = r.session();
    expectErr(await s.analyze(session, '-x'), 'InvalidArgument');
    expectErr(await s.analyze(session, 'main', { ours: '' }), 'InvalidArgument');
    expectErr(await s.analyze(session, 'nope'), 'UnknownRevision');
    expectErr(await s.analyze(session, 'main', { ours: 'nope' }), 'UnknownRevision');
    expectErr(await s.analyze(session, 'feature'), 'Unsupported');
    r.failNext('log.mergeBase', fakeError('Io'));
    expectErr(await s.analyze(session, 'feature'), 'Io');
    expectErr(
      await new MergeService({ executor: recorder().executor }).analyze(session, 'feature'),
      'Unsupported',
    );
  });
});

describe('SquashMergeService', () => {
  it('maps squash and suggests a message', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new SquashMergeService({ executor });
    const session = r.session();
    expectOk(await s.squash(session, 'feature'));
    expectOk(await s.squash(session, 'feature', { allowUnrelatedHistories: true }));
    expect(runs.map((x) => x.params)).toEqual([
      { source: 'feature', allowUnrelatedHistories: false },
      { source: 'feature', allowUnrelatedHistories: true },
    ]);
    expect(expectOk(await s.suggestedMessage(session, 'feature'))).toBe(
      'Squashed merge of feature\n\n* F\n',
    );
    expect(expectOk(await s.suggestedMessage(session, 'refs/heads/feature'))).toBe(
      'Squashed merge of feature\n\n* F\n',
    );
    expect(expectOk(await s.suggestedMessage(session, r.oid('b')))).toBe(
      `Squashed merge of ${r.oid('b')}\n`,
    );
    expectErr(await s.suggestedMessage(session, '-x'), 'InvalidArgument');
    r.failNext('log.search', fakeError('Io'));
    expectErr(await s.suggestedMessage(session, 'feature'), 'Io');
  });

  it('marks a cut list', async () => {
    const r = new FakeRepo();
    r.commit('base');
    let prev = 'base';
    for (let i = 0; i < 1002; i++) {
      r.commit(`x${String(i)}`, [prev], `s${String(i)}`);
      prev = `x${String(i)}`;
    }
    r.refs.set('refs/heads/long', r.oid(prev));
    const m = expectOk(
      await new SquashMergeService({ executor: recorder().executor }).suggestedMessage(
        r.session(),
        'long',
      ),
    );
    const lines = m.trimEnd().split('\n');
    expect(lines.at(-1)).toBe('* ...');
    expect(lines).toHaveLength(2 + 1000 + 1);
  });
});

describe('RebaseService', () => {
  it('plans a range oldest first, without merges', async () => {
    const r = linear();
    r.commit('m', ['c', 'f'], 'Merge');
    r.commit('d', ['m'], 'D');
    r.moveHead(r.oid('d'));
    const s = new RebaseService({ executor: recorder().executor });
    const plan = expectOk(await s.plan(r.session(), { upstream: r.oid('a') }));
    const order = plan.entries.map((e) => ('subject' in e ? e.subject : ''));
    expect([...order].sort()).toEqual(['B', 'C', 'D', 'F']);
    // Parents come first; the merge itself is left out.
    expect(order.indexOf('B')).toBeLessThan(order.indexOf('C'));
    expect(order.at(-1)).toBe('D');
    expect(plan.range).toEqual({ upstream: r.oid('a') });
    const root = expectOk(await s.plan(r.session(), { root: true }));
    expect(root.commits()[0]).toBe(r.oid('a'));
    const ranged = expectOk(await s.plan(r.session(), { from: r.oid('b'), to: 'feature' }));
    expect(ranged.entries.map((e) => ('subject' in e ? e.subject : ''))).toEqual(['F']);
    expectErr(await s.plan(r.session(), {}), 'InvalidArgument');
    expectErr(await s.plan(r.session(), { upstream: '-x' }), 'InvalidArgument');
    expectErr(await s.plan(r.session(), { upstream: r.oid('a') }, { limit: 2 }), 'InvalidArgument');
    r.failNext('log.search', fakeError('Io'));
    expectErr(await s.plan(r.session(), { upstream: r.oid('a') }), 'Io');
  });

  it('runs a plain plan without a todo and an edited one with it', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new RebaseService({ executor });
    const session = r.session();
    const plan = expectOk(await s.plan(session, { upstream: r.oid('a') }));
    expectOk(await s.run(session, plan));
    expectOk(await s.run(session, expectOk(plan.drop(0)), { autostash: false, updateRefs: true }));
    expectOk(
      await s.run(session, plan, { range: { onto: 'x', from: 'y', to: 'z' }, rebaseMerges: true }),
    );
    expect(runs[0]).toEqual({
      type: 'rebase',
      params: { upstream: r.oid('a'), root: false, rebaseMerges: false, updateRefs: false },
    });
    expect(runs[1]?.params).toMatchObject({
      autostash: false,
      updateRefs: true,
      plan: expect.any(Array) as unknown,
    });
    expect(runs[2]?.params).toEqual({
      onto: 'x',
      from: 'y',
      to: 'z',
      root: false,
      rebaseMerges: true,
      updateRefs: false,
    });
    expectErr(await s.run(session, RebasePlan.of(plan.entries)), 'InvalidArgument');
    expectErr(await s.run(session, RebasePlan.of([])), 'InvalidArgument');
    expect(runs).toHaveLength(3);
  });

  it('maps plain rebases and continue/skip/abort', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new RebaseService({ executor });
    const session = r.session();
    expectOk(await s.rebase(session, { upstream: 'main' }));
    expectOk(
      await s.rebase(
        session,
        { onto: 'main', from: 'x', to: 'y' },
        { autostash: true, rebaseMerges: 'rebase-cousins', updateRefs: true },
      ),
    );
    expectOk(await s.rebase(session, { root: true }));
    expectErr(await s.rebase(session, {}), 'InvalidArgument');
    expectOk(await s.continue(session));
    expectOk(await s.skip(session));
    expectOk(await s.abort(session));
    expect(runs.map((x) => [x.type, x.params])).toEqual([
      ['rebase', { upstream: 'main', root: false, rebaseMerges: false, updateRefs: false }],
      [
        'rebase',
        {
          onto: 'main',
          from: 'x',
          to: 'y',
          root: false,
          rebaseMerges: 'rebase-cousins',
          autostash: true,
          updateRefs: true,
        },
      ],
      ['rebase', { root: true, rebaseMerges: false, updateRefs: false }],
      ['rewrite.continue', { expect: 'rebase' }],
      ['rewrite.skip', { expect: 'rebase' }],
      ['rewrite.abort', { expect: 'rebase' }],
    ]);
  });

  it('rewords and drops from the graph (plans from the oldest selected commit)', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new RebaseService({ executor });
    const session = r.session();
    expectOk(await s.reword(session, r.oid('b'), 'New B\n'));
    expect(runs[0]?.params).toEqual({
      upstream: r.oid('a'),
      root: false,
      plan: [
        { action: 'reword', oid: r.oid('b'), subject: 'B', message: 'New B\n' },
        { action: 'pick', oid: r.oid('c'), subject: 'C' },
      ],
      rebaseMerges: false,
      updateRefs: false,
    });
    expectOk(await s.drop(session, [r.oid('c'), r.oid('b')]));
    expect(runs[1]?.params).toMatchObject({
      upstream: r.oid('a'),
      plan: [
        { action: 'drop', oid: r.oid('b') },
        { action: 'drop', oid: r.oid('c') },
      ],
    });
    expectOk(await s.reword(session, r.oid('a'), 'Root\n'));
    expect(runs[2]?.params).toMatchObject({ root: true });
  });

  it('refuses graph edits it cannot express', async () => {
    const r = linear();
    r.commit('m', ['c', 'f'], 'Merge');
    r.commit('d', ['m'], 'D');
    r.moveHead(r.oid('d'));
    const { runs, executor } = recorder();
    const s = new RebaseService({ executor });
    const session = r.session();
    expectErr(await s.drop(session, []), 'InvalidArgument');
    expectErr(await s.drop(session, ['xyz']), 'InvalidArgument');
    expectErr(await s.reword(session, r.oid('m'), 'x'), 'PreconditionFailed');
    expectErr(await s.reword(session, r.oid('b'), 'x'), 'PreconditionFailed');
    expectErr(await s.reword(session, r.oid('d'), '  '), 'InvalidArgument');
    r.commit('loose', ['a']);
    expectErr(await s.reword(session, r.oid('loose'), 'x'), 'PreconditionFailed');
    expectErr(await s.reword(session, '0'.repeat(40), 'x'), 'NotFound');
    r.failNext('log.isAncestor', fakeError('Io'));
    expectErr(await s.reword(session, r.oid('d'), 'x'), 'Io');
    r.failNext('log.search', fakeError('Io'));
    expectErr(await s.reword(session, r.oid('d'), 'x'), 'Io');
    expect(runs).toEqual([]);
  });

  it('finds the oldest of several selected commits', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new RebaseService({ executor });
    r.failNext('log.isAncestor', fakeError('Io'));
    expectErr(await s.drop(r.session(), [r.oid('c'), r.oid('b')]), 'Io');
    expectOk(await s.drop(r.session(), [r.oid('b'), r.oid('c')]));
    expect(runs[0]?.params).toMatchObject({ upstream: r.oid('a') });
  });
});

describe('CherryPickService', () => {
  it('maps picks, plans and runs plans onto HEAD', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new CherryPickService({ executor });
    const session = r.session();
    expectOk(await s.pick(session, r.oid('f')));
    expectOk(
      await s.pick(session, [r.oid('f'), r.oid('b')], {
        mainline: 1,
        noCommit: true,
        recordOrigin: true,
        allowEmpty: true,
        keepRedundant: true,
      }),
    );
    const plan = expectOk(await s.plan(session, [r.oid('f'), r.oid('b')]));
    expect(plan.entries).toEqual([
      { action: 'pick', oid: r.oid('f'), subject: 'F' },
      { action: 'pick', oid: r.oid('b'), subject: 'B' },
    ]);
    expectOk(await s.runPlan(session, expectOk(plan.squash(1, 'Both\n')), { autostash: true }));
    expectErr(await s.runPlan(session, expectOk(plan.setAction(0, 'squash'))), 'InvalidArgument');
    expectOk(await s.continue(session));
    expectOk(await s.skip(session));
    expectOk(await s.abort(session));
    expect(runs.map((x) => [x.type, x.params])).toEqual([
      [
        'cherryPick',
        {
          oids: [r.oid('f')],
          noCommit: false,
          recordOrigin: false,
          allowEmpty: false,
          keepRedundant: false,
        },
      ],
      [
        'cherryPick',
        {
          oids: [r.oid('f'), r.oid('b')],
          mainline: 1,
          noCommit: true,
          recordOrigin: true,
          allowEmpty: true,
          keepRedundant: true,
        },
      ],
      [
        'rebase',
        {
          upstream: 'HEAD',
          root: false,
          plan: [
            { action: 'pick', oid: r.oid('f'), subject: 'F' },
            { action: 'squash', oid: r.oid('b'), subject: 'B', message: 'Both\n' },
          ],
          rebaseMerges: false,
          autostash: true,
          updateRefs: false,
        },
      ],
      ['rewrite.continue', { expect: 'cherryPick' }],
      ['rewrite.skip', { expect: 'cherryPick' }],
      ['rewrite.abort', { expect: 'cherryPick' }],
    ]);
    expectErr(await s.plan(session, []), 'InvalidArgument');
    expectErr(await s.plan(session, ['nope']), 'InvalidArgument');
    expectErr(await s.plan(session, ['0'.repeat(40)]), 'NotFound');
  });
});

describe('ConflictService', () => {
  const conflictText = 'top\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nend\n';

  function setup(entries: ConflictEntry[] = [entry('f.txt'), entry('link', 'symlink')]) {
    const r = linear();
    r.op = { kind: 'merge', heads: [brand.oid(r.oid('f'))] };
    const fs = new InMemoryFileSystem();
    fs.seed({ '/repo/f.txt': conflictText });
    const ports = fakePorts({
      sequencer: {
        state: () =>
          Promise.resolve(ok({ operation: r.op, conflicts: entries } satisfies SequencerState)),
      },
      conflicts: {
        stages: (_repo, path) =>
          Promise.resolve(ok({ path, kind: 'bothModified', type: 'file' as const })),
      },
    });
    const { runs, executor } = recorder();
    return { r, fs, ports, runs, s: new ConflictService({ executor, ports, fs }) };
  }

  it('lists conflicts with branch-named sides', async () => {
    const { r, s } = setup();
    const list = expectOk(await s.list(r.session()));
    expect(list.sides).toEqual({ ours: 'main', theirs: 'feature' });
    expect(list.entries.map((e) => e.path)).toEqual(['f.txt', 'link']);
    expect(list.operation.kind).toBe('merge');
  });

  it('parses a conflicted file with labels named after the branches', async () => {
    const { r, s } = setup();
    const view = expectOk(await s.parse(r.session(), '/repo/f.txt'));
    expect(view.path).toBe('f.txt');
    expect(view.file.chunks[0]?.ours).toBe('ours\n');
    expect(view.labels.ours.display).toBe('main');
    expect(view.labels.theirs.display).toBe('feature');
    expect(expectOk(await s.stages(r.session(), 'f.txt')).path).toBe('f.txt');
    expectErr(await s.stages(r.session(), '../x'), 'InvalidArgument');
  });

  it('refuses what it cannot parse', async () => {
    const { r, fs, ports, s } = setup([
      entry('f.txt'),
      entry('link', 'symlink'),
      entry('bin'),
      entry('big'),
      entry('gone'),
      entry('latin'),
    ]);
    fs.seed({
      '/repo/bin': new Uint8Array([97, 0, 98]),
      '/repo/latin': new Uint8Array([0x63, 0xe9]),
      '/repo/big': 'x',
    });
    const session = r.session();
    expectErr(await s.parse(session, 'nope.txt'), 'NotFound');
    expectErr(await s.parse(session, 'link'), 'PreconditionFailed');
    expectErr(await s.parse(session, 'bin'), 'PreconditionFailed');
    expectErr(await s.parse(session, 'latin'), 'PreconditionFailed');
    expectErr(await s.parse(session, 'gone'), 'NotFound');
    expectErr(await s.parse(session, '/elsewhere/f.txt'), 'InvalidArgument');
    const huge = new InMemoryFileSystem();
    huge.seed({ '/repo/big': new Uint8Array(33 * 1024 * 1024) });
    const big = new ConflictService({ executor: recorder().executor, ports, fs: huge });
    expectErr(await big.parse(session, 'big'), 'PreconditionFailed');
    expectErr(
      await new ConflictService({ executor: recorder().executor, ports }).parse(session, 'f.txt'),
      'Unsupported',
    );
    const bare = new FakeRepo({ bare: true });
    bare.commit('a');
    expectErr(await s.parse(bare.session(), 'f.txt'), 'PreconditionFailed');
    fs.failNext('readFile', fakeError('Io'));
    expectErr(await s.parse(session, 'f.txt'), 'Io');
    fs.failNext('stat', fakeError('Io'));
    expectErr(await s.parse(session, 'f.txt'), 'Io');
  });

  it('maps every resolution to its command; an unresolved model runs nothing', async () => {
    const { r, runs, s } = setup();
    const session = r.session();
    expectOk(await s.resolve(session, 'f.txt', { kind: 'ours' }));
    expectOk(await s.resolve(session, '/repo/f.txt', { kind: 'theirs' }));
    expectOk(await s.resolve(session, 'f.txt', { kind: 'delete' }));
    expectOk(await s.resolve(session, 'f.txt', { kind: 'text', text: 'x\r\n' }));
    const file = expectOk(parseConflicts(conflictText));
    expectErr(await s.resolve(session, 'f.txt', { kind: 'file', file }), 'Conflict');
    expectOk(
      await s.resolve(session, 'f.txt', { kind: 'file', file: expectOk(Resolve.takeTheirs(file)) }),
    );
    expectErr(await s.resolve(session, '../x', { kind: 'text', text: 'x' }), 'InvalidArgument');
    expectOk(await s.takeSide(session, ['a', '/repo/b'], 'ours'));
    expectErr(await s.takeSide(session, ['/x'], 'ours'), 'InvalidArgument');
    expectOk(await s.markResolved(session, ['a']));
    expect(runs.map((x) => [x.type, x.params])).toEqual([
      ['conflict.takeSide', { paths: ['f.txt'], side: 'ours' }],
      ['conflict.takeSide', { paths: ['f.txt'], side: 'theirs' }],
      ['conflict.resolve', { path: 'f.txt', content: { kind: 'delete' } }],
      ['conflict.resolve', { path: 'f.txt', content: { kind: 'text', text: 'x\r\n' } }],
      [
        'conflict.resolve',
        { path: 'f.txt', content: { kind: 'text', text: 'top\ntheirs\nend\n' } },
      ],
      ['conflict.takeSide', { paths: ['a', 'b'], side: 'ours' }],
      ['conflict.markResolved', { paths: ['a'] }],
    ]);
  });

  it('launches an external merge tool when the engine has one', async () => {
    const { r, s } = setup();
    expectErr(
      await s.launchTool(r.session(), 'f.txt', { executable: 'meld', args: [] }),
      'Unsupported',
    );
    const launched: unknown[] = [];
    const ports = fakePorts({
      mergeTool: {
        launch: (_repo, path, tool) => {
          launched.push([path, tool.executable]);
          return Promise.resolve(ok({ exitCode: 0, resolved: true }));
        },
      },
    });
    const withTool = new ConflictService({ executor: recorder().executor, ports });
    expect(
      expectOk(
        await withTool.launchTool(r.session(), 'f.txt', { executable: 'meld', args: ['$MERGED'] }),
      ),
    ).toEqual({
      exitCode: 0,
      resolved: true,
    });
    expect(launched).toEqual([['f.txt', 'meld']]);
    expectErr(
      await withTool.launchTool(r.session(), '../f', { executable: 'm', args: [] }),
      'InvalidArgument',
    );
    expectErr(
      await new ConflictService({ executor: recorder().executor }).launchTool(r.session(), 'f', {
        executable: 'm',
        args: [],
      }),
      'Unsupported',
    );
  });
});

describe('OperationStateService', () => {
  const state = (over: Partial<SequencerState> = {}): SequencerState => ({
    operation: { kind: 'none' },
    conflicts: [],
    ...over,
  });
  const sides = { ours: 'main', theirs: '' };

  it('derives the banner actions from the state', () => {
    expect(bannerOf(state(), sides).actions).toEqual({
      continue: false,
      skip: false,
      abort: false,
    });
    expect(
      bannerOf(state({ operation: { kind: 'merge', heads: [] }, conflicts: [entry('x')] }), sides)
        .actions,
    ).toEqual({ continue: false, skip: false, abort: true });
    const rebase = bannerOf(
      state({
        operation: { kind: 'rebase', interactive: true, current: 2, total: 5 },
        stoppedAt: brand.oid('a'.repeat(40)),
        remaining: 3,
      }),
      sides,
    );
    expect(rebase.actions).toEqual({ continue: true, skip: true, abort: true });
    expect(rebase.progress).toEqual({ current: 2, total: 5 });
    expect(rebase.remaining).toBe(3);
    expect(rebase.stoppedAt).toBe('a'.repeat(40));
    expect(
      bannerOf(state({ operation: { kind: 'rebase', interactive: false } }), sides).progress,
    ).toBeUndefined();
    expect(bannerOf(state({ operation: { kind: 'bisect' } }), sides).actions).toEqual({
      continue: false,
      skip: false,
      abort: false,
    });
    expect(
      bannerOf(state({ operation: { kind: 'revert', head: brand.oid('a'.repeat(40)) } }), sides)
        .actions.skip,
    ).toBe(true);
    expect(sameBanner(bannerOf(state(), sides), bannerOf(state(), sides))).toBe(true);
  });

  it('gets the banner, and maps the actions with the expected operation', async () => {
    const r = linear();
    r.op = { kind: 'cherryPick', head: brand.oid(r.oid('f')) };
    const ports = fakePorts({
      sequencer: { state: () => Promise.resolve(ok(state({ operation: r.op }))) },
    });
    const { runs, executor } = recorder();
    const s = new OperationStateService({ executor, ports });
    const b = expectOk(await s.get(r.session()));
    expect(b.kind).toBe('cherryPick');
    expect(b.sides).toEqual({ ours: 'main', theirs: 'feature' });
    expectOk(await s.continue(r.session()));
    expectOk(await s.skip(r.session(), { expect: 'cherryPick' }));
    expectOk(await s.abort(r.session(), { expect: 'cherryPick' }));
    expect(runs.map((x) => [x.type, x.params])).toEqual([
      ['rewrite.continue', {}],
      ['rewrite.skip', { expect: 'cherryPick' }],
      ['rewrite.abort', { expect: 'cherryPick' }],
    ]);
    expectErr(await new OperationStateService({ executor }).get(r.session()), 'Unsupported');
    r.failNext('refs.list', fakeError('Io'));
    expectErr(await s.get(r.session()), 'Io');
  });

  it('watch reports the banner now and after relevant changes, once per distinct banner', async () => {
    const r = linear();
    let n = 0;
    const ports = fakePorts({
      sequencer: {
        state: () => {
          n++;
          if (n === 3) return Promise.resolve({ ok: false, error: fakeError('Io') });
          return Promise.resolve(ok(state({ operation: r.op })));
        },
      },
    });
    const s = new OperationStateService({ executor: recorder().executor, ports });
    const session = r.session();
    const seen: OperationBanner[] = [];
    const w = s.watch(session, (b) => {
      seen.push(b);
      if (b.kind === 'rebase') throw new Error('listener defect');
    });
    await expect.poll(() => seen.length).toBe(1);
    const fire = (areas: string[]) => {
      session.events.emit('repo.changed', {
        areas: areas as never,
        generations: session.generations.current(),
        cause: 'command',
      });
    };
    fire(['index']);
    await expect.poll(() => n).toBe(2);
    expect(seen).toHaveLength(1);
    fire(['opState']);
    await expect.poll(() => n).toBe(3);
    r.op = { kind: 'rebase', interactive: false };
    fire(['config']);
    fire(['opState']);
    fire(['opState']);
    await expect.poll(() => seen.length).toBe(2);
    expect(r.logger.records.some((x) => x.msg === 'banner listener threw')).toBe(true);
    w.release();
    w.release();
    r.op = { kind: 'none' };
    fire(['opState']);
    await new Promise((res) => setTimeout(res, 20));
    expect(seen).toHaveLength(2);
  });
});

describe('ConflictPreventionService', () => {
  it('matches target patterns over full and short names, with exclusions', () => {
    const refs = [
      'refs/heads/main',
      'refs/heads/release/1',
      'refs/heads/release/2',
      'refs/heads/release/x/y',
      'refs/remotes/origin/main',
      'refs/remotes/origin/HEAD',
      'refs/remotes/origin/wip-1',
    ].map((name) => ({ name: brand.ref(name) }));
    expect(matchTargets(['main'], refs)).toEqual(['refs/heads/main']);
    expect(matchTargets(['origin/*'], refs)).toEqual([
      'refs/remotes/origin/main',
      'refs/remotes/origin/wip-1',
    ]);
    expect(matchTargets(['origin/*', '!origin/wip-*'], refs)).toEqual(['refs/remotes/origin/main']);
    expect(matchTargets(['release/*'], refs)).toEqual([
      'refs/heads/release/1',
      'refs/heads/release/2',
    ]);
    expect(matchTargets(['release/**'], refs)).toHaveLength(3);
    // A re-included ref moves to the end; matching stays linear over many refs.
    expect(matchTargets(['origin/*', '!origin/main', 'origin/main'], refs).at(-1)).toBe(
      'refs/remotes/origin/main',
    );
    const many = Array.from({ length: 50_000 }, (_, i) => ({
      name: brand.ref(`refs/remotes/origin/b${String(i)}`),
    }));
    const t0 = performance.now();
    expect(matchTargets(['origin/**', '!origin/b1'], many)).toHaveLength(49_999);
    expect(performance.now() - t0).toBeLessThan(2_000);
    expect(matchTargets(['refs/heads/release/?'], refs)).toHaveLength(2);
    expect(matchTargets(['main', 'refs/heads/main'], refs)).toEqual(['refs/heads/main']);
    expect(matchTargets(['m.in'], refs)).toEqual([]);
  });

  function prevention() {
    const r = linear();
    r.commit('k', ['c'], 'K');
    r.refs.set('refs/heads/ahead', r.oid('k'));
    r.commit('x', ['b'], 'X');
    r.refs.set('refs/heads/clash', r.oid('x'));
    r.commit('o', [], 'O');
    r.refs.set('refs/heads/orphan', r.oid('o'));
    r.refs.set('refs/remotes/origin/main', r.oid('f'));
    r.upstreams.set('refs/heads/main', 'refs/remotes/origin/main');
    const ports = fakePorts({
      merge: {
        preview: (_repo, _base, _ours, theirs) => {
          if (theirs === r.oid('o'))
            return Promise.resolve({ ok: false, error: fakeError('UnrelatedHistories') });
          if (theirs === r.oid('f'))
            return Promise.resolve({ ok: false, error: fakeError('GitFailed') });
          return Promise.resolve(
            ok({
              tree: brand.oid('e'.repeat(40)),
              clean: false,
              conflicts: [entry('c.txt')],
              messages: [],
            }),
          );
        },
      },
    });
    return { r, ports };
  }

  it('classifies targets', async () => {
    const { r, ports } = prevention();
    const s = new ConflictPreventionService({ executor: recorder().executor, ports });
    const rep = expectOk(
      await s.check(r.session(), {
        targets: ['ahead', 'clash', 'orphan', 'feature', 'main', 'gone'],
      }),
    );
    expect(rep.source).toBe(r.oid('c'));
    expect(rep.conflicted).toBe(true);
    expect(rep.targets.map((t) => [t.name, t.status, t.conflicts, t.error])).toEqual([
      ['ahead', 'fastForward', [], undefined],
      ['clash', 'conflicts', ['c.txt'], undefined],
      ['orphan', 'unrelated', [], undefined],
      ['feature', 'error', [], 'GitFailed'],
    ]);
    const def = expectOk(await s.check(r.session()));
    expect(def.targets.map((t) => [t.ref, t.status, t.error])).toEqual([
      ['refs/remotes/origin/main', 'error', 'GitFailed'],
    ]);
    const few = expectOk(
      await s.check(r.session(), { targets: ['ahead', 'clash'], maxTargets: 1 }),
    );
    expect(few.targets).toHaveLength(1);
    r.onBranch('feature');
    expect(expectOk(await s.check(r.session())).targets).toEqual([]);
  });

  it('returns cancellation, unborn HEAD and missing ports as errors', async () => {
    const { r, ports } = prevention();
    const s = new ConflictPreventionService({ executor: recorder().executor, ports });
    const c = new AbortController();
    c.abort();
    expectErr(await s.check(r.session(), { targets: ['clash'], signal: c.signal }), 'Cancelled');
    r.failNext('log.isAncestor', fakeError('Cancelled'));
    expectErr(await s.check(r.session(), { targets: ['clash'] }), 'Cancelled');
    r.failNext('log.isAncestor', fakeError('Io'));
    const one = expectOk(await s.check(r.session(), { targets: ['clash'] }));
    expect(one.targets[0]?.status).toBe('error');
    expectErr(await s.check(new FakeRepo().session(), {}), 'PreconditionFailed');
    expectErr(
      await new ConflictPreventionService({ executor: recorder().executor }).check(r.session()),
      'Unsupported',
    );
    r.failNext('refs.list', fakeError('Io'));
    expectErr(await s.check(r.session()), 'Io');
    r.failNext('discovery.head', fakeError('Io'));
    expectErr(await s.check(r.session()), 'Io');
  });

  it('attach checks now and after ref changes (debounced), reporting errors', async () => {
    const { r, ports } = prevention();
    const clock = new FakeClock();
    const s = new ConflictPreventionService({ executor: recorder().executor, ports, clock });
    const session = r.session();
    const reports: PreventionReport[] = [];
    const errors: string[] = [];
    const w = s.attach(session, {
      targets: ['clash'],
      debounceMs: 100,
      onReport: (x) => reports.push(x),
      onError: (e) => errors.push(e.code),
    });
    await expect.poll(() => reports.length).toBe(1);
    const fire = (areas: string[]) => {
      session.events.emit('repo.changed', {
        areas: areas as never,
        generations: session.generations.current(),
        cause: 'watcher',
      });
    };
    fire(['refs']);
    fire(['refs']);
    fire(['index']);
    await clock.advance(99);
    expect(reports).toHaveLength(1);
    await clock.advance(1);
    await expect.poll(() => reports.length).toBe(2);
    r.failNext('refs.list', fakeError('Io'));
    fire(['head']);
    await clock.advance(100);
    await expect.poll(() => errors).toEqual(['Io']);
    w.release();
    w.release();
    fire(['refs']);
    await clock.advance(100);
    expect(reports).toHaveLength(2);
  });

  it('attach without a clock checks immediately; a listener defect is logged', async () => {
    const { r, ports } = prevention();
    const s = new ConflictPreventionService({ executor: recorder().executor, ports });
    const session = r.session();
    let n = 0;
    const w = s.attach(session, {
      targets: ['clash'],
      onReport: () => {
        n++;
        throw new Error('defect');
      },
    });
    await expect.poll(() => n).toBe(1);
    session.events.emit('repo.changed', {
      areas: ['refs'],
      generations: session.generations.current(),
      cause: 'watcher',
    });
    await expect.poll(() => n).toBe(2);
    expect(r.logger.records.some((x) => x.msg === 'conflict prevention listener threw')).toBe(true);
    w.release();
  });
});

describe('GitflowService', () => {
  it('reads config, defaults and the prefixed branches', async () => {
    const r = linear();
    const { runs, executor } = recorder();
    const s = new GitflowService({ executor });
    const session = r.session();
    expect(expectOk(await s.config(session))).toBeNull();
    expect(expectOk(await s.branches(session))).toEqual([]);
    expect(expectOk(await s.defaults(session))).toMatchObject({ main: 'main', develop: 'develop' });
    r.config.push(
      { key: 'gitflow.branch.master', value: 'main', scope: 'local', origin: 'x' },
      { key: 'gitflow.branch.develop', value: 'develop', scope: 'local', origin: 'x' },
      { key: 'gitflow.prefix.feature', value: 'f', scope: 'local', origin: 'x' },
      { key: 'gitflow.prefix.bugfix', value: 'fix/', scope: 'local', origin: 'x' },
      { key: 'gitflow.prefix.support', value: '', scope: 'local', origin: 'x' },
    );
    r.refs.set('refs/heads/fix/one', r.oid('a'));
    r.refs.set('refs/heads/foo', r.oid('a'));
    r.refs.set('refs/heads/release/1.0', r.oid('a'));
    expect(expectOk(await s.branches(session))).toEqual(
      [
        { kind: 'bugfix', name: 'one', ref: 'refs/heads/fix/one' },
        { kind: 'feature', name: 'eature', ref: 'refs/heads/feature' },
        { kind: 'feature', name: 'oo', ref: 'refs/heads/foo' },
        { kind: 'release', name: '1.0', ref: 'refs/heads/release/1.0' },
      ].sort((a, b) => (a.ref < b.ref ? -1 : 1)),
    );
    expectOk(await s.init(session, expectOk(await s.defaults(session))));
    expectOk(await s.start(session, 'feature', 'x'));
    expectOk(await s.start(session, 'hotfix', 'y', { base: 'main' }));
    expectOk(await s.finish(session, 'release', '1.0'));
    expectOk(
      await s.finish(session, 'feature', 'x', { tagMessage: 't', keepBranch: true, rebase: true }),
    );
    expect(runs.map((x) => x.type)).toEqual([
      'gitflow.init',
      'gitflow.start',
      'gitflow.start',
      'gitflow.finish',
      'gitflow.finish',
    ]);
    expect(runs[2]?.params).toEqual({ kind: 'hotfix', name: 'y', base: 'main' });
    expect(runs[3]?.params).toEqual({
      kind: 'release',
      name: '1.0',
      keepBranch: false,
      rebase: false,
    });
    expect(runs[4]?.params).toEqual({
      kind: 'feature',
      name: 'x',
      tagMessage: 't',
      keepBranch: true,
      rebase: true,
    });
  });

  it('defaults to master or the checked-out branch when main does not exist', async () => {
    const s = new GitflowService({ executor: recorder().executor });
    const r = new FakeRepo();
    r.commit('a');
    r.refs.set('refs/heads/master', r.oid('a'));
    r.refs.delete('refs/heads/main');
    r.onBranch('master');
    expect(expectOk(await s.defaults(r.session())).main).toBe('master');
    r.refs.set('refs/heads/develop', r.oid('a'));
    r.refs.delete('refs/heads/master');
    r.onBranch('develop');
    expect(expectOk(await s.defaults(r.session()))).toMatchObject({
      main: 'develop',
      develop: 'dev',
    });
    r.detach('a');
    expect(expectOk(await s.defaults(r.session())).main).toBe('main');
    r.failNext('refs.list', fakeError('Io'));
    expectErr(await s.defaults(r.session()), 'Io');
    r.failNext('discovery.head', fakeError('Io'));
    expectErr(await s.defaults(r.session()), 'Io');
    r.failNext('config.list', fakeError('Io'));
    expectErr(await s.branches(r.session()), 'Io');
  });
});

describe('createRewriteServices', () => {
  it('wires every service', () => {
    const { executor } = recorder();
    const all = createRewriteServices({
      executor,
      journal: {} as never,
      ports: fakePorts(),
      fs: new InMemoryFileSystem(),
      clock: new FakeClock(),
    });
    expect(Object.keys(all).sort()).toEqual([
      'cherryPick',
      'conflictPrevention',
      'conflicts',
      'gitflow',
      'merge',
      'operationState',
      'rebase',
      'squashMerge',
      'undo',
    ]);
    expect(Object.keys(createRewriteServices({ executor, journal: {} as never }))).toHaveLength(9);
  });
});
