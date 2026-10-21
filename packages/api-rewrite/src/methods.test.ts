/**
 * Unit tests of the rewrite method group over fake services: argument mapping of every method,
 * session resolution, operation ids, cancellation, DTO shapes, plan handling and the banner
 * events.
 */
import { afterEach, describe, expect, it } from 'vitest';

import { RebasePlan } from '@git-averse/application';
import { eventually as poll } from '@git-averse/testing';

import { noBanner, oid, rebaseBanner } from './__fixtures__/fake-services.js';
import { bootUnit, type UnitRig } from './__fixtures__/unit-rig.js';
import type { RewriteMethodName } from './schemas.js';

/** Polls an assertion until it holds. */
const eventually = (assertion: () => void) =>
  poll(() => {
    assertion();
    return true;
  });

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

type Answer =
  | { ok: true; value: Record<string, unknown> }
  | { ok: false; error: { code: string; message: { fallback: string } } };

const must = (r: Answer): Record<string, unknown> => {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
};

const code = (r: Answer): string => {
  if (r.ok) throw new Error('expected an error');
  return r.error.code;
};

/** Calls a method of the group with a repository id. */
function call(
  method: RewriteMethodName,
  params: Record<string, unknown> = {},
  options: Record<string, unknown> = {},
): Promise<Answer> {
  return rig.client.call(method as never, { repoId: rig.repoId, ...params } as never, options);
}

/** Calls of the services, the banner watch (started with the server) aside. */
const serviceCalls = () => rig.calls.filter((c) => c.method !== 'operation.watch');

/** The options argument (last) of the recorded call `n` of `method`. */
const optionsOf = (method: string, n = 0) => {
  const args = rig.callsTo(method)[n]?.args ?? [];
  return args.at(-1) as Record<string, unknown>;
};

describe('merge', () => {
  it('merge.run passes source and options (defaults omitted) and maps the outcome', async () => {
    rig = await bootUnit();
    const r = must(await call('merge.run', { source: 'topic' }));
    expect(r).toMatchObject({
      opId: 'op-1',
      journalEntryId: 'j-1',
      value: { status: 'completed', pre: { ref: 'refs/heads/main' } },
    });
    const c = rig.callsTo('merge.merge')[0];
    expect((c?.args[0] as { id: string }).id).toBe(rig.repoId);
    expect(c?.args[1]).toBe('topic');
    const o = optionsOf('merge.merge');
    expect(o).not.toHaveProperty('ff');
    expect(o).not.toHaveProperty('message');
    expect(o).not.toHaveProperty('noVerify');
    await call('merge.run', {
      source: 'topic',
      ff: 'no',
      message: 'msg\r\nbody',
      allowUnrelatedHistories: true,
      noVerify: true,
    });
    expect(optionsOf('merge.merge', 1)).toMatchObject({
      ff: 'no',
      message: 'msg\r\nbody',
      allowUnrelatedHistories: true,
      noVerify: true,
    });
  });

  it('the operation id of a request is its correlation id', async () => {
    rig = await bootUnit();
    must(await call('merge.run', { source: 't' }, { correlationId: 'corr-7' }));
    expect(optionsOf('merge.merge')['opId']).toBe('corr-7');
    expect(optionsOf('merge.merge')['correlationId']).toBe('corr-7');
  });

  it('merge.fastForward passes target and branch', async () => {
    rig = await bootUnit();
    must(await call('merge.fastForward', { target: 'origin/main' }));
    expect(rig.callsTo('merge.fastForward')[0]?.args[1]).toBe('origin/main');
    expect(optionsOf('merge.fastForward')).not.toHaveProperty('branch');
    must(await call('merge.fastForward', { target: 'x', branch: 'dev' }));
    expect(optionsOf('merge.fastForward', 1)).toMatchObject({ branch: 'dev' });
  });

  it('merge.squash and merge.squashMessage', async () => {
    rig = await bootUnit();
    const r = must(await call('merge.squash', { source: 'topic', allowUnrelatedHistories: true }));
    expect(r).toMatchObject({ value: { status: 'squashed' } });
    expect(optionsOf('squash.squash')).toMatchObject({ allowUnrelatedHistories: true });
    expect(must(await call('merge.squashMessage', { source: 'topic' }))).toEqual({
      message: 'Squashed merge of topic\n',
    });
    expect(rig.callsTo('squash.suggestedMessage')[0]?.args[1]).toBe('topic');
  });

  it('merge.analyze maps the preview and passes ours', async () => {
    rig = await bootUnit();
    const r = must(await call('merge.analyze', { source: 'topic', ours: 'dev' }));
    expect(r).toMatchObject({
      upToDate: false,
      fastForward: false,
      mergeBase: oid('c'),
      preview: { clean: false, conflicts: [{ path: 'a.txt' }] },
    });
    expect(optionsOf('merge.analyze')).toMatchObject({ ours: 'dev' });
  });
});

describe('rebase', () => {
  it('rebase.plan maps the plan and passes range and limit', async () => {
    rig = await bootUnit();
    const r = must(await call('rebase.plan', { range: { upstream: 'main' }, limit: 50 }));
    expect(r).toMatchObject({
      plain: true,
      range: { upstream: 'main' },
      entries: [
        { action: 'pick', oid: oid('1'), subject: 'one' },
        { action: 'pick', oid: oid('2'), subject: 'two' },
      ],
    });
    expect(r['todo']).toBe(`pick ${oid('1')} one\npick ${oid('2')} two\n`);
    const c = rig.callsTo('rebase.plan')[0];
    expect(c?.args[1]).toEqual({ upstream: 'main' });
    expect(optionsOf('rebase.plan')).toMatchObject({ limit: 50 });
  });

  it('rebase.todo validates and renders; an invalid plan is InvalidArgument', async () => {
    rig = await bootUnit();
    const good = must(
      await rig.client.call('rebase.todo', {
        entries: [
          { action: 'pick', oid: oid('1') },
          { action: 'squash', oid: oid('2') },
        ],
      } as never),
    );
    expect(good['todo']).toBe(`pick ${oid('1')}\nsquash ${oid('2')}\n`);
    expect(good['plain']).toBe(false);
    const bad = (await rig.client.call('rebase.todo', {
      entries: [{ action: 'squash', oid: oid('2') }],
    } as never)) as Answer;
    expect(code(bad)).toBe('InvalidArgument');
    const empty = (await rig.client.call('rebase.todo', { entries: [] })) as Answer;
    expect(code(empty)).toBe('InvalidArgument');
  });

  it('rebase.parseTodo reads git syntax, CRLF and message comments; errors name a line', async () => {
    rig = await bootUnit();
    const text = `p ${oid('1')} one\r\nr ${oid('2')} two\r\n# git-averse message: "new\\nmsg"\r\nx make\r\n`;
    const r = must(
      await rig.client.call('rebase.parseTodo', {
        text,
        range: { upstream: 'm' },
      }),
    );
    expect(r['entries']).toEqual([
      { action: 'pick', oid: oid('1'), subject: 'one' },
      { action: 'reword', oid: oid('2'), subject: 'two', message: 'new\nmsg' },
      { action: 'exec', command: 'make' },
    ]);
    expect(r['range']).toEqual({ upstream: 'm' });
    const bad = (await rig.client.call('rebase.parseTodo', { text: 'bogus' })) as Answer;
    expect(code(bad)).toBe('InvalidArgument');
    const abbrev = (await rig.client.call('rebase.parseTodo', {
      text: 'pick abc1234 x',
    })) as Answer;
    expect(code(abbrev)).toBe('InvalidArgument');
  });

  it('rebase.run without a plan is a plain rebase of the range with options', async () => {
    rig = await bootUnit();
    must(
      await call('rebase.run', {
        range: { upstream: 'main', onto: 'dev' },
        rebaseMerges: 'rebase-cousins',
        autostash: false,
        updateRefs: true,
      }),
    );
    expect(rig.callsTo('rebase.run')).toHaveLength(0);
    const c = rig.callsTo('rebase.rebase')[0];
    expect(c?.args[1]).toEqual({ upstream: 'main', onto: 'dev' });
    expect(optionsOf('rebase.rebase')).toMatchObject({
      rebaseMerges: 'rebase-cousins',
      autostash: false,
      updateRefs: true,
    });
  });

  it('rebase.run without plan or range is InvalidArgument and runs nothing', async () => {
    rig = await bootUnit();
    expect(code(await call('rebase.run', {}))).toBe('InvalidArgument');
    expect(rig.calls.filter((c) => c.method.startsWith('rebase.'))).toHaveLength(0);
  });

  it('rebase.run with a plan runs exactly that plan', async () => {
    rig = await bootUnit();
    const entries = [
      { action: 'pick', oid: oid('1') },
      { action: 'reword', oid: oid('2'), message: 'better' },
    ];
    must(await call('rebase.run', { plan: entries, range: { upstream: 'main' } }));
    const plan = rig.callsTo('rebase.run')[0]?.args[1] as RebasePlan;
    expect(plan).toBeInstanceOf(RebasePlan);
    expect(plan.entries).toEqual(entries);
    expect(plan.range).toEqual({ upstream: 'main' });
    expect(plan.isPlain).toBe(false);
    expect(rig.callsTo('rebase.rebase')).toHaveLength(0);
  });

  it('an invalid plan is refused by the service error, which passes through', async () => {
    rig = await bootUnit();
    rig.failNext('rebase.run', 'InvalidArgument');
    expect(
      code(await call('rebase.run', { plan: [{ action: 'break' }], range: { upstream: 'm' } })),
    ).toBe('InvalidArgument');
  });

  it('rebase.reword and rebase.drop', async () => {
    rig = await bootUnit();
    must(await call('rebase.reword', { oid: oid('1'), message: 'new', autostash: true }));
    expect(rig.callsTo('rebase.reword')[0]?.args.slice(1, 3)).toEqual([oid('1'), 'new']);
    expect(optionsOf('rebase.reword')).toMatchObject({ autostash: true });
    must(await call('rebase.drop', { oids: [oid('1'), oid('2')] }));
    expect(rig.callsTo('rebase.drop')[0]?.args[1]).toEqual([oid('1'), oid('2')]);
    expect(optionsOf('rebase.drop')).not.toHaveProperty('autostash');
  });
});

describe('cherry-pick', () => {
  it('cherryPick.run passes oids and flags and maps picked', async () => {
    rig = await bootUnit();
    const r = must(
      await call('cherryPick.run', {
        oids: [oid('1'), 'topic~2'],
        mainline: 1,
        noCommit: true,
        recordOrigin: true,
        allowEmpty: false,
        keepRedundant: true,
      }),
    );
    expect(r).toMatchObject({ value: { picked: 1, status: 'completed' } });
    expect(rig.callsTo('cherryPick.pick')[0]?.args[1]).toEqual([oid('1'), 'topic~2']);
    expect(optionsOf('cherryPick.pick')).toMatchObject({
      mainline: 1,
      noCommit: true,
      recordOrigin: true,
      allowEmpty: false,
      keepRedundant: true,
    });
  });

  it('cherryPick.plan and runPlan', async () => {
    rig = await bootUnit();
    const p = must(await call('cherryPick.plan', { oids: [oid('1'), oid('2')] }));
    expect((p['entries'] as unknown[]).length).toBe(2);
    expect(rig.callsTo('cherryPick.plan')[0]?.args[1]).toEqual([oid('1'), oid('2')]);
    must(
      await call('cherryPick.runPlan', {
        plan: [
          { action: 'pick', oid: oid('1') },
          { action: 'squash', oid: oid('2') },
        ],
        autostash: true,
      }),
    );
    const plan = rig.callsTo('cherryPick.runPlan')[0]?.args[1] as RebasePlan;
    expect(plan.entries.map((e) => e.action)).toEqual(['pick', 'squash']);
    expect(optionsOf('cherryPick.runPlan')).toMatchObject({ autostash: true });
  });
});

describe('operation', () => {
  it('operation.state maps the banner', async () => {
    rig = await bootUnit();
    const r = must(await call('operation.state'));
    expect(r).toMatchObject({
      kind: 'rebase',
      progress: { current: 1, total: 3 },
      sides: { ours: 'main', theirs: 'topic' },
      actions: { continue: false, skip: true, abort: true },
    });
  });

  it.each([
    ['operation.continue', 'operation.continue', { status: 'completed' }],
    ['operation.skip', 'operation.skip', { status: 'upToDate', head: null }],
    ['operation.abort', 'operation.abort', { aborted: 'rebase' }],
  ] as const)('%s passes the expected kind', async (method, fake, value) => {
    rig = await bootUnit();
    const r = must(await call(method, { expect: 'rebase' }));
    expect(r['value']).toMatchObject(value);
    expect(optionsOf(fake)).toMatchObject({ expect: 'rebase' });
    must(await call(method));
    expect(optionsOf(fake, 1)).not.toHaveProperty('expect');
  });

  it('a Stale-like service refusal reaches the client with its code', async () => {
    rig = await bootUnit();
    rig.failNext('operation.continue', 'Conflict');
    expect(code(await call('operation.continue', { expect: 'merge' }))).toBe('Conflict');
  });
});

describe('conflicts', () => {
  it('conflicts.list maps entries and sides', async () => {
    rig = await bootUnit();
    const r = must(await call('conflicts.list'));
    expect(r).toMatchObject({
      operation: { kind: 'merge' },
      sides: { ours: 'main', theirs: 'topic' },
      entries: [{ path: 'a.txt', kind: 'bothModified', ours: { mode: '100644' } }],
    });
  });

  it('conflicts.stages passes path and maxBytes and maps the stage texts', async () => {
    rig = await bootUnit();
    const r = must(await call('conflicts.stages', { path: 'a.txt', maxBytes: 1024 }));
    expect(r).toMatchObject({
      base: { text: 'base\n' },
      ours: { text: 'ours\n' },
      theirs: { text: 'theirs\n' },
    });
    expect(rig.callsTo('conflicts.stages')[0]?.args[1]).toBe('a.txt');
    expect(optionsOf('conflicts.stages')).toMatchObject({ maxBytes: 1024 });
  });

  it('conflicts.parse maps segments, markers style and labels', async () => {
    rig = await bootUnit();
    const r = must(await call('conflicts.parse', { path: 'a.txt' }));
    expect(r).toMatchObject({ path: 'a.txt', style: 'diff3', eol: 'lf', markerSize: 7 });
    expect((r['segments'] as { kind: string }[]).map((s) => s.kind)).toEqual([
      'context',
      'conflict',
    ]);
    expect(r['sides']).toMatchObject({ ours: { display: 'main' }, theirs: { display: 'topic' } });
  });

  it('takeSide, resolve and markResolved map their arguments', async () => {
    rig = await bootUnit();
    must(await call('conflicts.takeSide', { paths: ['a.txt', 'b.txt'], side: 'theirs' }));
    expect(rig.callsTo('conflicts.takeSide')[0]?.args.slice(1, 3)).toEqual([
      ['a.txt', 'b.txt'],
      'theirs',
    ]);
    must(
      await call('conflicts.resolve', {
        path: 'a.txt',
        resolution: { kind: 'text', text: 'x\r\n' },
      }),
    );
    expect(rig.callsTo('conflicts.resolve')[0]?.args.slice(1, 3)).toEqual([
      'a.txt',
      { kind: 'text', text: 'x\r\n' },
    ]);
    must(await call('conflicts.resolve', { path: 'a.txt', resolution: { kind: 'delete' } }));
    must(await call('conflicts.markResolved', { paths: ['a.txt'] }));
    expect(rig.callsTo('conflicts.markResolved')[0]?.args[1]).toEqual(['a.txt']);
    expect(optionsOf('conflicts.markResolved')['opId']).toBeTypeOf('string');
  });

  it('launchTool passes the tool and maps the result', async () => {
    rig = await bootUnit();
    const r = must(
      await call('conflicts.launchTool', {
        path: 'a.txt',
        tool: { executable: 'meld', args: ['$LOCAL', '$MERGED'], trustExitCode: true },
      }),
    );
    expect(r).toEqual({ exitCode: 0, resolved: true });
    expect(rig.callsTo('conflicts.launchTool')[0]?.args.slice(1, 3)).toEqual([
      'a.txt',
      { executable: 'meld', args: ['$LOCAL', '$MERGED'], trustExitCode: true },
    ]);
  });

  it('launchTool omits trustExitCode when absent', async () => {
    rig = await bootUnit();
    must(await call('conflicts.launchTool', { path: 'a', tool: { executable: 'meld', args: [] } }));
    expect(rig.callsTo('conflicts.launchTool')[0]?.args[2]).toEqual({
      executable: 'meld',
      args: [],
    });
  });
});

describe('sessions and errors', () => {
  const repoMethods: [RewriteMethodName, Record<string, unknown>][] = [
    ['merge.run', { source: 't' }],
    ['merge.fastForward', { target: 't' }],
    ['merge.squash', { source: 't' }],
    ['merge.squashMessage', { source: 't' }],
    ['merge.analyze', { source: 't' }],
    ['rebase.plan', { range: { upstream: 'm' } }],
    ['rebase.run', { range: { upstream: 'm' } }],
    ['rebase.reword', { oid: oid('1'), message: 'm' }],
    ['rebase.drop', { oids: [oid('1')] }],
    ['cherryPick.run', { oids: [oid('1')] }],
    ['cherryPick.plan', { oids: [oid('1')] }],
    ['cherryPick.runPlan', { plan: [{ action: 'pick', oid: oid('1') }] }],
    ['operation.state', {}],
    ['operation.continue', {}],
    ['operation.skip', {}],
    ['operation.abort', {}],
    ['conflicts.list', {}],
    ['conflicts.stages', { path: 'a' }],
    ['conflicts.parse', { path: 'a' }],
    ['conflicts.takeSide', { paths: ['a'], side: 'ours' }],
    ['conflicts.resolve', { path: 'a', resolution: { kind: 'ours' } }],
    ['conflicts.markResolved', { paths: ['a'] }],
    ['conflicts.launchTool', { path: 'a', tool: { executable: 'meld', args: [] } }],
  ];

  it.each(repoMethods)(
    '%s on a repository that is not open is NotFound and calls no service',
    async (method, params) => {
      rig = await bootUnit();
      const r = (await rig.client.call(
        method as never,
        { repoId: 'r-999', ...params } as never,
      )) as Answer;
      expect(code(r)).toBe('NotFound');
      expect(serviceCalls()).toHaveLength(0);
    },
  );

  it('service errors pass through with their code', async () => {
    rig = await bootUnit();
    rig.failNext('merge.merge', 'Conflict');
    expect(code(await call('merge.run', { source: 't' }))).toBe('Conflict');
    rig.failNext('conflicts.list', 'NotFound');
    expect(code(await call('conflicts.list'))).toBe('NotFound');
    rig.failNext('rebase.plan', 'InvalidArgument');
    expect(code(await call('rebase.plan', { range: { upstream: 'x' } }))).toBe('InvalidArgument');
  });

  it('invalid params never reach a service', async () => {
    rig = await bootUnit();
    expect(code(await call('merge.run', { source: '--upload-pack=evil' }))).toBe('InvalidArgument');
    expect(code(await call('conflicts.markResolved', { paths: [] }))).toBe('InvalidArgument');
    expect(serviceCalls()).toHaveLength(0);
  });

  it('cancelling the request aborts the signal the service got', async () => {
    rig = await bootUnit();
    const release = rig.hold('merge.merge');
    const pending = call('merge.run', { source: 't' }, { requestId: 'req-1' });
    await eventually(() => {
      expect(rig.callsTo('merge.merge')).toHaveLength(1);
    });
    const signal = optionsOf('merge.merge')['signal'] as AbortSignal;
    expect(signal.aborted).toBe(false);
    rig.client.cancel('req-1');
    await eventually(() => {
      expect(signal.aborted).toBe(true);
    });
    release();
    const r = await pending;
    expect(code(r)).toBe('Cancelled');
  });
});

describe('operation.changed events', () => {
  it('the first banner is not sent when nothing is in progress', async () => {
    rig = await bootUnit();
    await eventually(() => {
      expect(rig.watching()).toBe(1);
    });
    expect(rig.events).toEqual([]);
  });

  it('banner changes reach the client scoped to the repository, the end included', async () => {
    rig = await bootUnit();
    await eventually(() => {
      expect(rig.watching()).toBe(1);
    });
    rig.pushBanner(undefined, rebaseBanner);
    await eventually(() => {
      expect(rig.events).toHaveLength(1);
    });
    expect(rig.events[0]).toMatchObject({
      name: 'operation.changed',
      payload: { repoId: rig.repoId, banner: { kind: 'rebase', actions: { skip: true } } },
    });
    rig.pushBanner(undefined, noBanner);
    await eventually(() => {
      expect(rig.events).toHaveLength(2);
    });
    expect(rig.events[1]?.payload).toMatchObject({ banner: { kind: 'none' } });
  });

  it('a connection that did not open the repository gets nothing', async () => {
    rig = await bootUnit();
    const other = rig.connect();
    const seen: unknown[] = [];
    other.on('operation.changed', (p: unknown) => seen.push(p));
    await eventually(() => {
      expect(rig.watching()).toBe(1);
    });
    rig.pushBanner(undefined, rebaseBanner);
    await eventually(() => {
      expect(rig.events).toHaveLength(1);
    });
    expect(seen).toEqual([]);
  });

  it('closing the repository stops its watch; disposing the server stops every watch', async () => {
    rig = await bootUnit();
    await eventually(() => {
      expect(rig.watching()).toBe(1);
    });
    await rig.session.registry.close(rig.session.info.id);
    await eventually(() => {
      expect(rig.watching()).toBe(0);
    });
  });

  it('the watch is released when the server is disposed', async () => {
    rig = await bootUnit();
    await eventually(() => {
      expect(rig.watching()).toBe(1);
    });
    await rig.server.dispose();
    expect(rig.watching()).toBe(0);
  });
});
