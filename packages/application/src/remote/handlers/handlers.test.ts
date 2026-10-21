/**
 * Edge cases of the remote handlers run directly through the pipeline (stale parameters, engine
 * failures at every step), and of the ref replay used by fetch/pull undo.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import type { Oid } from '@git-averse/domain';
import type { ReadEngine, WriteEngine } from '@git-averse/ports';

import type { CommandContext, CommandSpec } from '../../commands/index.js';
import {
  RemoteWorld,
  codeOf,
  servicesOf,
  value,
  worldHarness,
  type WorldHarness,
} from '../__fixtures__/world.js';
import { replayRefChanges } from '../internal/ref-changes.js';
import { readRefs } from '../internal/support.js';
import type { RemoteServices } from '../remote-services.js';

let h: WorldHarness;
let s: RemoteServices;

beforeEach(async () => {
  h = await worldHarness(new RemoteWorld());
  s = servicesOf(h);
});
afterEach(async () => {
  s.dispose();
  await h.dispose();
});

const run = (type: string, params: unknown) =>
  h.executor.run(h.session, { type, params } as unknown as CommandSpec);

function ctx(): CommandContext {
  return {
    session: h.session,
    engine: h.world.engine as ReadEngine & WriteEngine,
    signal: new AbortController().signal,
    output: () => undefined,
    progress: () => undefined,
    logger: h.session.logger,
  };
}

const pullParams = {
  mode: 'auto',
  autostash: true,
  branch: 'refs/heads/main',
  remote: 'origin',
  upstream: 'refs/remotes/origin/main',
};

describe('pull handler with stale parameters', () => {
  it('refuses when another branch is checked out now (headMoved)', async () => {
    const base = h.world.tracked();
    h.world.local.refs.set('refs/heads/other', base);
    h.world.local.head = { kind: 'branch', ref: 'refs/heads/other' };
    const r = await run('pull', pullParams);
    expect(codeOf(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details['reason']).toBe('headMoved');
  });

  it('refuses a detached HEAD and an unborn branch', async () => {
    const base = h.world.tracked();
    h.world.local.head = { kind: 'detached', oid: base };
    expect(codeOf(await run('pull', pullParams))).toBe('DetachedHead');
    h.world.local.head = { kind: 'branch', ref: 'refs/heads/main' };
    h.world.local.refs.delete('refs/heads/main');
    const r = await run('pull', pullParams);
    expect(!r.ok && r.error.details['reason']).toBe('unbornBranch');
  });

  it('reports HEAD read failures', async () => {
    h.world.tracked();
    h.world.local.failNext('discovery.head', 'Io');
    expect(codeOf(await run('pull', pullParams))).toBe('Io');
  });

  it('reports a failure of each configuration read', async () => {
    h.world.tracked();
    const get = h.world.engine.config.get.bind(h.world.engine.config);
    for (const failAt of [2, 3]) {
      let n = 0;
      Object.assign(h.world.engine.config, {
        get: (...a: Parameters<typeof get>) => {
          n++;
          if (n === failAt) h.world.failNext('config.get', 'Io');
          return get(...a);
        },
      });
      expect(codeOf(await run('pull', pullParams))).toBe('Io');
    }
    Object.assign(h.world.engine.config, { get });
  });

  it('reports the second ancestry check failing', async () => {
    h.world.tracked();
    const r0 = h.world.remotes.get('origin');
    r0?.refs.set('refs/heads/main', h.world.commit([r0.refs.get('refs/heads/main')!]));
    const isAncestor = h.world.engine.log.isAncestor.bind(h.world.engine.log);
    let n = 0;
    Object.assign(h.world.engine.log, {
      isAncestor: (...a: Parameters<typeof isAncestor>) => {
        n++;
        if (n === 2) h.world.failNext('log.isAncestor', 'Io');
        return isAncestor(...a);
      },
    });
    expect(codeOf(await run('pull', pullParams))).toBe('Io');
  });

  it('reports a failing fast-forward and HEAD read after integrating', async () => {
    h.world.tracked();
    const r0 = h.world.remotes.get('origin');
    r0?.refs.set('refs/heads/main', h.world.commit([r0.refs.get('refs/heads/main')!]));
    h.world.local.failNext('reset.reset', 'WouldOverwrite');
    expect(codeOf(await run('pull', pullParams))).toBe('WouldOverwrite');
  });

  it('undo and redo report HEAD read failures', async () => {
    h.world.tracked();
    const r0 = h.world.remotes.get('origin');
    r0?.refs.set('refs/heads/main', h.world.commit([r0.refs.get('refs/heads/main')!]));
    value(await s.pull.pull(h.session));
    h.world.local.failNext('discovery.head', 'Io');
    expect((await h.undo()).ok).toBe(false);
    value(await h.undo());
    h.world.local.failNext('discovery.head', 'Io');
    expect((await h.redo()).ok).toBe(false);
    value(await h.redo());
  });

  it('undo rolls HEAD forward again when the fetched refs fail to move back', async () => {
    h.world.tracked();
    const r0 = h.world.remotes.get('origin')!;
    const next = h.world.commit([r0.refs.get('refs/heads/main')!]);
    r0.refs.set('refs/heads/main', next);
    value(await s.pull.pull(h.session));
    h.world.local.failNext('refUpdate.update', 'Io');
    expect(codeOf(await h.undo())).toBe('Io');
    expect(h.world.local.headOid()).toBe(next);
  });
});

describe('fetch record handler', () => {
  const oidA = 'a'.repeat(40);
  it('reports ref read failures in preconditions and execute', async () => {
    h.world.tracked();
    h.world.local.refs.set('refs/remotes/origin/x', oidA as Oid);
    const params = {
      remotes: ['origin'],
      updates: [{ ref: 'refs/remotes/origin/x', kind: 'created', from: null, to: oidA }],
    };
    h.world.local.failNext('refs.list', 'Io');
    expect(codeOf(await run('fetch', params))).toBe('Io');
    // Preconditions pass, the snapshot reads refs, then execute's read fails.
    const list = h.world.engine.refs.list.bind(h.world.engine.refs);
    let n = 0;
    Object.assign(h.world.engine.refs, {
      list: (...a: Parameters<typeof list>) => {
        n++;
        return n > 1 && a[1]?.patterns?.[0] === 'refs/remotes/origin/x'
          ? Promise.resolve({ ok: false as const, error: { code: 'Io' } as never })
          : list(...a);
      },
    });
    expect((await run('fetch', params)).ok).toBe(false);
    Object.assign(h.world.engine.refs, { list });
  });
});

describe('remote handlers report engine failures', () => {
  it('remote.remove: every read before removing', async () => {
    h.world.tracked();
    for (const fail of [
      () => {
        h.world.failNext('config.list', 'Io');
      },
      () => {
        h.world.failNext('config.get', 'Io');
      },
      () => {
        h.world.local.failNext('refs.list', 'Io');
      },
      () => {
        h.world.failNext('remove', 'Io');
      },
    ]) {
      fail();
      expect((await s.remotes.remove(h.session, 'origin')).ok).toBe(false);
      expect(h.world.remotes.has('origin')).toBe(true);
    }
  });

  it('remote.remove: the branch listing failing', async () => {
    h.world.tracked();
    const list = h.world.engine.refs.list.bind(h.world.engine.refs);
    Object.assign(h.world.engine.refs, {
      list: (...a: Parameters<typeof list>) =>
        a[1]?.patterns?.[0] === 'refs/heads/'
          ? Promise.resolve({ ok: false as const, error: { code: 'Io' } as never })
          : list(...a),
    });
    expect(codeOf(await s.remotes.remove(h.session, 'origin'))).toBe('Io');
    Object.assign(h.world.engine.refs, { list });
  });

  it('undo and redo of every remote command report a failing remote listing', async () => {
    const ops: [() => Promise<unknown>, string][] = [
      [() => s.remotes.add(h.session, { name: 'n', url: 'https://example.test/n.git' }), 'list'],
      [() => s.remotes.remove(h.session, 'origin'), 'list'],
      [() => s.remotes.rename(h.session, 'origin', 'renamed'), 'list'],
      [() => s.remotes.setUrl(h.session, 'origin', 'https://example.test/u.git'), 'config.list'],
    ];
    for (const [op, failing] of ops) {
      await op();
      h.world.failNext(failing, 'Io');
      expect((await h.undo()).ok).toBe(false);
      value(await h.undo());
      h.world.failNext(failing, 'Io');
      expect((await h.redo()).ok).toBe(false);
      value(await h.redo());
      value(await h.undo());
    }
  });

  it('preconditions report a failing remote listing', async () => {
    for (const op of [
      () => s.remotes.remove(h.session, 'origin'),
      () => s.remotes.rename(h.session, 'origin', 'x'),
      () => s.remotes.setUrl(h.session, 'origin', 'https://example.test/u.git'),
    ]) {
      h.world.failNext('list', 'Io');
      expect(codeOf(await op())).toBe('Io');
    }
    h.world.failNext('config.list', 'Io');
    expect(codeOf(await s.remotes.setUrl(h.session, 'origin', 'https://example.test/u.git'))).toBe(
      'Io',
    );
  });

  it('rename failures and a failing listing after a redo are reported', async () => {
    value(await s.remotes.rename(h.session, 'origin', 'up'));
    value(await h.undo());
    const list = h.world.port.list.bind(h.world.port);
    let n = 0;
    Object.assign(h.world.port, {
      list: (...a: Parameters<typeof list>) => {
        n++;
        if (n === 2) h.world.failNext('list', 'Io');
        return list(...a);
      },
    });
    expect((await h.redo()).ok).toBe(false);
    Object.assign(h.world.port, { list });
  });

  it('push: the branch listing and tracking read failing', async () => {
    h.world.tracked();
    const params = value(await s.push.resolve(h.session, {}));
    h.world.local.failNext('refs.list', 'Io');
    expect(codeOf(await run('push', params))).toBe('Io');
    const list = h.world.engine.refs.list.bind(h.world.engine.refs);
    Object.assign(h.world.engine.refs, {
      list: (...a: Parameters<typeof list>) =>
        a[1]?.patterns?.[0]?.startsWith('refs/remotes/') === true
          ? Promise.resolve({ ok: false as const, error: { code: 'Io' } as never })
          : list(...a),
    });
    expect(codeOf(await run('push', params))).toBe('Io');
    Object.assign(h.world.engine.refs, { list });
  });

  it('push resolution reports failing reads', async () => {
    h.world.tracked();
    h.world.failNext('config.get', 'Io');
    expect(codeOf(await s.push.push(h.session))).toBe('Io');
    h.world.local.failNext('discovery.head', 'Io');
    expect(codeOf(await s.push.push(h.session))).toBe('Io');
    h.world.local.failNext('refs.list', 'Io');
    expect(codeOf(await s.push.push(h.session, { branch: 'main' }))).toBe('Io');
    h.world.upstreams.clear();
    h.world.failNext('list', 'Io');
    expect(codeOf(await s.push.push(h.session, { setUpstream: true }))).toBe('Io');
    h.world.failNext('list', 'Io');
    expect(
      codeOf(await s.push.push(h.session, { setUpstream: { remote: 'origin', branch: 'x' } })),
    ).toBe('Io');
    h.world.failNext('config.get', 'Io');
    expect(codeOf(await s.push.push(h.session, { setUpstream: true }))).toBe('Io');
    // pushRemote read succeeds, remote.pushDefault fails.
    const get = h.world.engine.config.get.bind(h.world.engine.config);
    let n = 0;
    Object.assign(h.world.engine.config, {
      get: (...a: Parameters<typeof get>) => {
        n++;
        if (n === 2) h.world.failNext('config.get', 'Io');
        return get(...a);
      },
    });
    expect(codeOf(await s.push.push(h.session, { setUpstream: true }))).toBe('Io');
    Object.assign(h.world.engine.config, { get });
    // The suggestion listing fails after the default remote was found.
    const list = h.world.port.list.bind(h.world.port);
    let m = 0;
    Object.assign(h.world.port, {
      list: (...a: Parameters<typeof list>) => {
        m++;
        if (m === 2) h.world.failNext('list', 'Io');
        return list(...a);
      },
    });
    expect(codeOf(await s.push.push(h.session))).toBe('Io');
    Object.assign(h.world.port, { list });
  });

  it('pull resolution reports failing reads', async () => {
    h.world.tracked();
    h.world.local.failNext('refs.list', 'Io');
    expect(codeOf(await s.pull.pull(h.session))).toBe('Io');
  });
});

describe('replayRefChanges', () => {
  it('skips our own refs and does nothing for an empty list', async () => {
    const base = h.world.tracked();
    value(
      await replayRefChanges(
        ctx(),
        [{ ref: 'refs/git-averse/undo', kind: 'created', from: null, to: base }],
        'back',
        'test',
      ),
    );
    value(await replayRefChanges(ctx(), [], 'forward', 'test'));
  });

  it('refuses an invalid ref name and reports a failing read', async () => {
    const base = h.world.tracked();
    expect(
      codeOf(
        await replayRefChanges(
          ctx(),
          [{ ref: 'bad ref', kind: 'created', from: null, to: base }],
          'back',
          'test',
        ),
      ),
    ).toBe('InvalidArgument');
    h.world.local.failNext('refs.list', 'Io');
    expect(
      codeOf(
        await replayRefChanges(
          ctx(),
          [{ ref: 'refs/remotes/origin/main', kind: 'updated', from: base, to: base }],
          'back',
          'test',
        ),
      ),
    ).toBe('Io');
  });

  it('logs a failing rollback', async () => {
    const base = h.world.tracked();
    const next = h.world.commit([base]);
    h.world.local.refs.set('refs/remotes/origin/a', next);
    h.world.local.refs.set('refs/remotes/origin/b', next);
    const changes = [
      { ref: 'refs/remotes/origin/b', kind: 'created' as const, from: null, to: next },
      { ref: 'refs/remotes/origin/a', kind: 'updated' as const, from: base, to: next },
    ];
    // b is deleted, moving a back fails, and re-creating b (the rollback) fails too: logged.
    h.world.local.failNext('refUpdate.update', 'Io');
    h.world.local.failNext('refUpdate.update', 'Io');
    expect(codeOf(await replayRefChanges(ctx(), changes, 'back', 'test'))).toBe('Io');
    expect(h.session.logger.messages('error')).toContain('ref replay rollback failed');
  });

  it('reads more than one chunk of refs', async () => {
    const base = h.world.tracked();
    const names: string[] = [];
    for (let i = 0; i < 450; i++) {
      const name = `refs/remotes/origin/b${String(i)}`;
      h.world.local.refs.set(name, base);
      names.push(name);
    }
    const refs = value(await readRefs({ session: h.session, engine: h.world.engine }, names));
    expect(refs.size).toBe(450);
  });
});
