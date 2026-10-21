/**
 * Unit tests of the remote method group over fake services: argument mapping of every method,
 * session resolution, operation ids, cancellation, DTO shapes, the credential request/response
 * correlation, progress throttling and event forwarding.
 */
import { afterEach, describe, expect, it } from 'vitest';

import type { AskpassRequest, CredentialRequestEvent } from '@git-averse/application';
import { AppError, err, ok, secret } from '@git-averse/kernel';
import { eventually } from '@git-averse/testing';

import { sampleRemote } from './__fixtures__/fake-services.js';
import { bootUnit, type UnitRig } from './__fixtures__/unit-rig.js';
import { redactedText } from './dto.js';
import type { RemoteMethodName } from './schemas.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

const must = <T>(
  r: { ok: true; value: T } | { ok: false; error: { code: string; message: { fallback: string } } },
): T => {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
};

const code = (r: { ok: boolean; error?: { code: string } }): string => {
  if (r.ok) throw new Error('expected an error');
  return r.error?.code ?? '';
};

/** Calls a method of the group with a repository id. */
async function call(method: RemoteMethodName, params: Record<string, unknown> = {}) {
  return rig.client.call(method as never, { repoId: rig.repoId, ...params } as never) as Promise<
    | { ok: true; value: Record<string, unknown> }
    | { ok: false; error: { code: string; message: { fallback: string } } }
  >;
}

describe('remotes', () => {
  it('remote.list maps remotes', async () => {
    rig = await bootUnit();
    const r = must(await call('remote.list'));
    expect(r['remotes']).toEqual([sampleRemote]);
    expect(rig.callsTo('remotes.list')).toHaveLength(1);
    expect((rig.callsTo('remotes.list')[0]?.args[0] as { id: string }).id).toBe(rig.repoId);
  });

  it('remote.list redacts URLs that still carry credentials', async () => {
    rig = await bootUnit();
    rig.script['remotes.list'] = () => [
      {
        ...sampleRemote,
        fetchUrl: 'https://me:hunter2pass@example.test/r.git',
        pushUrls: ['https://me:hunter2pass@example.test/p.git'],
        credentialsInUrl: true,
      },
    ];
    const r = must(await call('remote.list'));
    expect(JSON.stringify(r)).not.toContain('hunter2pass');
    expect(JSON.stringify(r)).toContain('example.test/r.git');
  });

  it('remote.add passes name, url and noTags (default omitted) and the journal entry id', async () => {
    rig = await bootUnit();
    const r = must(await call('remote.add', { name: 'up', url: 'https://x.test/u.git' }));
    expect(r).toMatchObject({ opId: 'op-1', journalEntryId: 'j1', value: { name: 'origin' } });
    expect(rig.callsTo('remotes.add')[0]?.args[1]).toEqual({
      name: 'up',
      url: 'https://x.test/u.git',
    });
    await call('remote.add', { name: 'up', url: 'u', noTags: true });
    expect(rig.callsTo('remotes.add')[1]?.args[1]).toEqual({ name: 'up', url: 'u', noTags: true });
  });

  it('remote.remove, rename, setUrl map their results', async () => {
    rig = await bootUnit();
    const removed = must(await call('remote.remove', { name: 'origin' }));
    expect(removed).toMatchObject({
      journalEntryId: 'j2',
      value: {
        url: sampleRemote.fetchUrl,
        refs: [{ ref: 'refs/remotes/origin/main' }],
        upstreams: [{ branch: 'main' }],
      },
    });
    expect(rig.callsTo('remotes.remove')[0]?.args[1]).toBe('origin');
    const renamed = must(await call('remote.rename', { from: 'origin', to: 'up' }));
    expect(renamed).toMatchObject({ value: { name: 'up' } });
    expect(rig.callsTo('remotes.rename')[0]?.args.slice(1, 3)).toEqual(['origin', 'up']);
    const set = must(
      await call('remote.setUrl', { name: 'origin', url: 'https://n.test/a.git', push: true }),
    );
    expect(set).toMatchObject({ value: { previous: null } });
    expect(rig.callsTo('remotes.setUrl')[0]?.args.slice(1, 4)).toEqual([
      'origin',
      'https://n.test/a.git',
      { push: true },
    ]);
  });

  it('remote.setUrl never echoes a previous URL with credentials', async () => {
    rig = await bootUnit();
    rig.script['remotes.setUrl'] = () => ({
      opId: 'o',
      value: { remote: sampleRemote, previous: 'https://u:pw0rdpw0rd@h.test/r.git' },
      warnings: [],
    });
    const r = must(await call('remote.setUrl', { name: 'origin', url: 'https://n.test/a.git' }));
    expect(JSON.stringify(r)).not.toContain('pw0rdpw0rd');
  });

  it('uses the correlation id as operation id', async () => {
    rig = await bootUnit();
    must(
      await rig.client.call(
        'remote.add',
        { repoId: rig.repoId, name: 'up', url: 'u' },
        { correlationId: 'corr-1' },
      ),
    );
    expect((rig.callsTo('remotes.add')[0]?.args[2] as { opId: string }).opId).toBe('corr-1');
  });

  it('remote.refs by remote name needs an open repository', async () => {
    rig = await bootUnit();
    const r = must(
      await call('remote.refs', { remote: 'origin', heads: true, patterns: ['main'] }),
    );
    expect(r).toEqual({
      refs: [{ name: 'refs/heads/main', oid: 'a'.repeat(40) }],
      head: 'refs/heads/main',
    });
    const args = rig.callsTo('remotes.lsRemote')[0]?.args;
    expect((args?.[0] as { id: string }).id).toBe(rig.repoId);
    expect(args?.[1]).toBe('origin');
    expect(args?.[2]).toMatchObject({ heads: true, patterns: ['main'] });
  });

  it.each([
    'https://example.test/r.git',
    'git@example.test:o/r.git',
    '/srv/git/r.git',
    'C:\\git\\r.git',
    'file:///x/y.git',
  ])('remote.refs without a repository accepts the URL or path %s', async (remote) => {
    rig = await bootUnit();
    const r = await rig.client.call('remote.refs', { remote });
    must(r);
    expect(rig.callsTo('remotes.lsRemote')[0]?.args[0]).toBeNull();
  });

  it.each(['origin', 'relative/path', '..', 'upstream'])(
    'remote.refs without a repository refuses the bare name %s (no cwd-relative paths)',
    async (remote) => {
      rig = await bootUnit();
      const r = await rig.client.call('remote.refs', { remote });
      expect(code(r)).toBe('InvalidArgument');
      expect(rig.callsTo('remotes.lsRemote')).toHaveLength(0);
    },
  );

  it('remote.refs maps peeled tags and symrefs', async () => {
    rig = await bootUnit();
    rig.script['remotes.lsRemote'] = () => ({
      refs: [
        { name: 'refs/tags/v1', oid: 'a'.repeat(40), peeled: 'b'.repeat(40) },
        { name: 'HEAD', oid: 'c'.repeat(40), symref: 'refs/heads/main' },
      ],
      head: null,
    });
    const r = must(await call('remote.refs', { remote: 'origin' }));
    expect(r['refs']).toEqual([
      { name: 'refs/tags/v1', oid: 'a'.repeat(40), peeled: 'b'.repeat(40) },
      { name: 'HEAD', oid: 'c'.repeat(40), symref: 'refs/heads/main' },
    ]);
    expect(r['head']).toBeNull();
  });
});

describe('session resolution and errors', () => {
  it('a repository that is not open answers NotFound for every repository method', async () => {
    rig = await bootUnit();
    const gone = rig.repoId.replace(/.$/, (c) => (c === 'x' ? 'y' : 'x'));
    for (const [method, params] of [
      ['remote.list', {}],
      ['fetch.run', {}],
      ['pull.run', {}],
      ['push.run', {}],
      ['push.preview', {}],
      ['lfs.status', {}],
      ['proxy.readConfig', {}],
      ['autoFetch.status', {}],
    ] as const) {
      const r = await rig.client.call(method as never, { repoId: gone, ...params } as never);
      expect(code(r as never), method).toBe('NotFound');
    }
    expect(rig.calls).toHaveLength(0);
  });

  it('a malformed repository id fails validation before any service runs', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('remote.list', { repoId: '' });
    expect(code(r)).toBe('InvalidArgument');
    expect(rig.calls).toHaveLength(0);
  });

  it.each(['AuthFailed', 'Cancelled', 'NotFound', 'InvalidArgument'] as const)(
    'a service error %s reaches the client with its code',
    async (c) => {
      rig = await bootUnit();
      rig.failNext('fetch.fetch', c);
      expect(code(await call('fetch.run'))).toBe(c);
    },
  );

  it('error details are redacted at the boundary', async () => {
    rig = await bootUnit();
    rig.script['push.push'] = () =>
      err(
        AppError.create({
          code: 'AuthFailed',
          message: { key: 'x', fallback: 'denied for https://me:topsecretvalue@h.test/r.git' },
        }),
      );
    const r = await call('push.run');
    expect(JSON.stringify(r)).not.toContain('topsecretvalue');
  });

  it('unknown parameters are rejected (strict schemas)', async () => {
    rig = await bootUnit();
    expect(code(await call('remote.list', { extra: 1 }))).toBe('InvalidArgument');
  });
});

describe('fetch and auto-fetch', () => {
  it('fetch.run maps options and the outcome', async () => {
    rig = await bootUnit();
    rig.script['fetch.fetch'] = () =>
      ok({
        remotes: ['origin'],
        updates: [
          {
            ref: 'refs/remotes/origin/main',
            kind: 'updated',
            from: 'a'.repeat(40),
            to: 'b'.repeat(40),
          },
        ],
        journalEntryId: 'jf',
        warnings: [
          { code: 'fetch.notRecorded', message: { key: 'k', fallback: 'cannot be undone' } },
        ],
      });
    const r = must(
      await call('fetch.run', {
        remotes: ['origin'],
        prune: true,
        pruneTags: false,
        tags: true,
        depth: 3,
        unshallow: false,
        record: false,
      }),
    );
    expect(r).toMatchObject({
      journalEntryId: 'jf',
      value: { remotes: ['origin'], updates: [{ kind: 'updated' }] },
      warnings: [{ code: 'fetch.notRecorded' }],
    });
    const [, req, o] = rig.callsTo('fetch.fetch')[0]?.args ?? [];
    expect(req).toEqual({
      remotes: ['origin'],
      prune: true,
      pruneTags: false,
      tags: true,
      depth: 3,
      unshallow: false,
    });
    expect(o).toMatchObject({ record: false });
  });

  it('fetch.run without options fetches everything', async () => {
    rig = await bootUnit();
    const r = must(await call('fetch.run'));
    expect(r).toMatchObject({ value: { remotes: 'all', updates: [] }, warnings: [] });
    expect(rig.callsTo('fetch.fetch')[0]?.args[1]).toEqual({});
  });

  it('cancelling the request aborts the signal the service got', async () => {
    rig = await bootUnit();
    const release = rig.hold('fetch.fetch');
    rig.script['fetch.fetch'] = (_s: unknown, _r: unknown, o: { signal?: AbortSignal }) => {
      return ok({ remotes: 'all', updates: [], warnings: [], seen: o.signal?.aborted });
    };
    const pending = rig.client.call('fetch.run', { repoId: rig.repoId }, { requestId: 'req-1' });
    await eventually(() => rig.callsTo('fetch.fetch').length === 1);
    rig.client.cancel('req-1');
    expect(code(await pending)).toBe('Cancelled');
    const signal = (rig.callsTo('fetch.fetch')[0]?.args[2] as { signal: AbortSignal }).signal;
    await eventually(() => signal.aborted);
    release();
  });

  it('forwards throttled progress as network.progress events scoped to the repository', async () => {
    rig = await bootUnit({ limits: { progressThrottleMs: 100 } });
    const other = rig.connect();
    const seenByOther: unknown[] = [];
    other.on('network.progress', (e) => seenByOther.push(e));
    rig.script['fetch.fetch'] = async (
      _s: unknown,
      _r: unknown,
      o: { onProgress: (e: unknown) => void },
    ) => {
      const meter = (current: number, done = false) => ({
        kind: 'progress',
        source: 'remote',
        phase: 'receiving',
        title: 'Receiving objects',
        current,
        total: 100,
        percent: current,
        bytes: null,
        bytesPerSecond: null,
        done,
      });
      for (let i = 1; i <= 50; i++) o.onProgress(meter(i));
      o.onProgress({
        kind: 'message',
        source: 'remote',
        text: 'remote: from https://u:abcdefgh@h.test/r',
      });
      await rig.session.clock.advance(150);
      o.onProgress(meter(100, true));
      return ok({ remotes: 'all', updates: [], warnings: [] });
    };
    must(await call('fetch.run'));
    await eventually(() => rig.events.some((e) => (e.payload as { done?: boolean }).done === true));
    const payloads = rig.events
      .filter((e) => e.name === 'network.progress')
      .map((e) => e.payload as Record<string, unknown>);
    // 50 meters collapse into: the first, the held latest (trailing, after the message), done.
    const meters = payloads.filter((p) => p['kind'] === 'progress');
    expect(meters.length).toBeLessThanOrEqual(4);
    expect(meters[0]?.['current']).toBe(1);
    expect(meters.at(-1)).toMatchObject({ current: 100, done: true });
    expect(payloads.every((p) => p['operation'] === 'fetch' && p['repoId'] === rig.repoId)).toBe(
      true,
    );
    const message = payloads.find((p) => p['kind'] === 'message');
    expect(JSON.stringify(message)).not.toContain('abcdefgh');
    // The meter before the message was flushed first: order is preserved.
    expect(payloads.indexOf(message as never)).toBeGreaterThan(0);
    expect(seenByOther).toEqual([]);
  });

  it('autoFetch.configure, status, pause and resume', async () => {
    rig = await bootUnit();
    expect(must(await call('autoFetch.configure', { intervalMin: 5, immediate: true }))).toBeNull();
    expect(rig.callsTo('autoFetch.configure')[0]?.args[1]).toEqual({
      intervalMin: 5,
      immediate: true,
    });
    expect(must(await call('autoFetch.status'))).toEqual({ configured: false, pauses: [] });
    rig.script['autoFetch.status'] = () => ({
      intervalMin: 5,
      running: false,
      due: true,
      failures: 2,
      nextAt: null,
    });
    expect(must(await call('autoFetch.status'))).toEqual({
      configured: true,
      intervalMin: 5,
      running: false,
      due: true,
      failures: 2,
      nextAt: null,
      pauses: [],
    });
    expect(must(await rig.client.call('autoFetch.pause', { reason: 'offline' }))).toEqual({
      pauses: ['offline'],
    });
    expect(must(await rig.client.call('autoFetch.pause', { reason: 'user' }))).toEqual({
      pauses: ['offline', 'user'],
    });
    expect(must(await rig.client.call('autoFetch.resume', { reason: 'offline' }))).toEqual({
      pauses: ['user'],
    });
    expect(must(await rig.client.call('autoFetch.resume', {}))).toEqual({ pauses: [] });
  });

  it('autoFetch.configure rejects an interval outside 0..60 at the boundary', async () => {
    rig = await bootUnit();
    expect(code(await call('autoFetch.configure', { intervalMin: 61 }))).toBe('InvalidArgument');
    expect(code(await call('autoFetch.configure', { intervalMin: -1 }))).toBe('InvalidArgument');
    expect(rig.callsTo('autoFetch.configure')).toHaveLength(0);
  });

  it('autoFetch.configure surfaces the scheduler error', async () => {
    rig = await bootUnit();
    rig.script['autoFetch.configure'] = () =>
      err(AppError.create({ code: 'InvalidArgument', message: { key: 'k', fallback: 'bad' } }));
    expect(code(await call('autoFetch.configure', { intervalMin: 5 }))).toBe('InvalidArgument');
  });

  it('forwards auto-fetch events to connections watching the repository', async () => {
    rig = await bootUnit();
    const other = rig.connect();
    const seenByOther: unknown[] = [];
    other.on('autoFetch.started', (e) => seenByOther.push(e));
    rig.autoFetchEvents.emit('autoFetch.started', { repoId: rig.repoId });
    rig.autoFetchEvents.emit('autoFetch.finished', { repoId: rig.repoId, updates: 2 });
    rig.autoFetchEvents.emit('autoFetch.failed', {
      repoId: rig.repoId,
      error: AppError.create({
        code: 'AuthFailed',
        message: { key: 'k', fallback: 'no https://u:zzzzzzzz@h.test/' },
      }),
      retryInMs: 120_000,
    });
    await eventually(() => rig.events.some((e) => e.name === 'autoFetch.failed'));
    expect(rig.events.map((e) => e.name)).toEqual([
      'autoFetch.started',
      'autoFetch.finished',
      'autoFetch.failed',
    ]);
    expect(rig.events[2]?.payload).toMatchObject({
      error: { code: 'AuthFailed' },
      retryInMs: 120_000,
    });
    expect(JSON.stringify(rig.events)).not.toContain('zzzzzzzz');
    expect(seenByOther).toEqual([]);
  });
});

describe('pull and push', () => {
  it('pull.run maps mode and autostash and the result', async () => {
    rig = await bootUnit();
    const r = must(await call('pull.run', { mode: 'rebase', autostash: false }));
    expect(r).toMatchObject({
      journalEntryId: 'j5',
      value: { status: 'upToDate', strategy: 'ffOnly', conflicts: 0 },
    });
    expect(rig.callsTo('pull.pull')[0]?.args[1]).toEqual({ mode: 'rebase', autostash: false });
    await call('pull.run');
    expect(rig.callsTo('pull.pull')[1]?.args[1]).toEqual({});
  });

  it('pull.run reports conflicts and the autostash outcome', async () => {
    rig = await bootUnit();
    rig.script['pull.pull'] = () => ({
      opId: 'o',
      warnings: [],
      value: {
        branch: 'refs/heads/main',
        upstream: 'refs/remotes/origin/main',
        strategy: 'rebase',
        status: 'conflicts',
        before: 'a'.repeat(40),
        after: 'a'.repeat(40),
        fetched: [],
        conflicts: 3,
        autostash: 'conflicted',
      },
    });
    expect(must(await call('pull.run'))).toMatchObject({
      value: { status: 'conflicts', conflicts: 3, autostash: 'conflicted' },
    });
  });

  it('push.run maps every option', async () => {
    rig = await bootUnit();
    const r = must(
      await call('push.run', {
        branch: 'feature',
        force: 'lease',
        expect: null,
        setUpstream: { remote: 'origin', branch: 'f2' },
        followTags: true,
        noVerify: true,
      }),
    );
    expect(r).toMatchObject({
      value: { remote: 'origin', updates: [{ status: 'fastForward' }], forced: false },
    });
    expect(rig.callsTo('push.push')[0]?.args[1]).toEqual({
      branch: 'feature',
      force: 'lease',
      expect: null,
      setUpstream: { remote: 'origin', branch: 'f2' },
      followTags: true,
      noVerify: true,
    });
  });

  it('push.run keeps the no-upstream prompt details of the service error', async () => {
    rig = await bootUnit();
    rig.script['push.push'] = () =>
      err(
        AppError.create({
          code: 'PreconditionFailed',
          message: { key: 'push.noUpstream', fallback: 'no upstream' },
          details: { reason: 'noUpstream', suggestedRemote: 'origin', suggestedBranch: 'feature' },
        }),
      );
    const r = await call('push.run');
    expect(r).toMatchObject({
      ok: false,
      error: {
        code: 'PreconditionFailed',
        details: { reason: 'noUpstream', suggestedRemote: 'origin' },
      },
    });
  });

  it('push.run rejection details survive (lease suggestion)', async () => {
    rig = await bootUnit();
    rig.script['push.push'] = () =>
      err(
        AppError.create({
          code: 'NonFastForward',
          message: { key: 'push.nff', fallback: 'rejected' },
          details: { suggestion: 'forceWithLease', expect: 'a'.repeat(40) },
        }),
      );
    expect(await call('push.run')).toMatchObject({
      ok: false,
      error: { code: 'NonFastForward', details: { suggestion: 'forceWithLease' } },
    });
  });

  it('push.preview returns the plan without pushing', async () => {
    rig = await bootUnit();
    const r = must(await call('push.preview', { setUpstream: true }));
    expect(r).toMatchObject({ remote: 'origin', force: false, setUpstream: false });
    expect(rig.callsTo('push.push')).toHaveLength(0);
    expect(rig.callsTo('push.resolve')[0]?.args[1]).toEqual({ setUpstream: true });
  });

  it('push.tags maps "all" and lists; push.deleteRefs maps branches and tags', async () => {
    rig = await bootUnit();
    must(await call('push.tags', { tags: 'all' }));
    must(await call('push.tags', { remote: 'up', tags: ['v1', 'refs/tags/v2'] }));
    expect(rig.callsTo('push.pushTags').map((c) => c.args[1])).toEqual([
      { tags: 'all' },
      { remote: 'up', tags: ['v1', 'refs/tags/v2'] },
    ]);
    must(await call('push.deleteRefs', { remote: 'origin', branches: ['old'], tags: ['v0'] }));
    expect(rig.callsTo('push.deleteRemoteRefs')[0]?.args[1]).toEqual({
      remote: 'origin',
      branches: ['old'],
      tags: ['v0'],
    });
  });

  it('push.deleteRefs refuses an empty request without calling the service', async () => {
    rig = await bootUnit();
    expect(code(await call('push.deleteRefs', { remote: 'origin' }))).toBe('InvalidArgument');
    expect(code(await call('push.deleteRefs', { remote: 'origin', branches: [], tags: [] }))).toBe(
      'InvalidArgument',
    );
    expect(rig.callsTo('push.deleteRemoteRefs')).toHaveLength(0);
  });

  it('push.commitAndPush: completed result carries both steps', async () => {
    rig = await bootUnit();
    const r = must(
      await call('push.commitAndPush', {
        commit: { message: 'm', amend: false },
        push: { followTags: true },
      }),
    );
    expect(r).toMatchObject({
      status: 'completed',
      steps: [
        { name: 'commit', status: 'ok', value: { journalEntryId: 'jc' } },
        { name: 'push', status: 'ok' },
      ],
    });
    const args = rig.callsTo('commitAndPush')[0]?.args;
    expect(args?.[1]).toEqual({ message: 'm', amend: false });
    expect(args?.[2]).toEqual({ followTags: true });
  });

  it('push.commitAndPush: a failed push is a partial result (the commit stays), error redacted', async () => {
    rig = await bootUnit();
    rig.script['commitAndPush'] = () => ({
      status: 'partial',
      steps: [
        {
          name: 'commit',
          status: 'ok',
          value: { opId: 'c', value: { oid: 'c'.repeat(40) }, warnings: [], journalEntryId: 'jc' },
        },
        {
          name: 'push',
          status: 'failed',
          error: AppError.create({
            code: 'AuthFailed',
            message: { key: 'k', fallback: 'denied https://u:sssssss1@h.test/r' },
          }),
        },
      ],
    });
    const r = must(await call('push.commitAndPush', { commit: { message: 'm' } }));
    expect(r).toMatchObject({
      status: 'partial',
      steps: [{ status: 'ok' }, { name: 'push', status: 'failed', error: { code: 'AuthFailed' } }],
    });
    expect(JSON.stringify(r)).not.toContain('sssssss1');
  });

  it('push.commitAndPush: skipped steps and a first-step failure', async () => {
    rig = await bootUnit();
    rig.script['commitAndPush'] = () => ({
      status: 'partial',
      steps: [
        { name: 'commit', status: 'ok', value: { opId: 'c', value: null, warnings: [] } },
        { name: 'push', status: 'skipped' },
      ],
    });
    expect(must(await call('push.commitAndPush', { commit: { message: 'm' } }))).toMatchObject({
      steps: [{ status: 'ok' }, { status: 'skipped' }],
    });
    rig.failNext('commitAndPush', 'InvalidArgument');
    expect(code(await call('push.commitAndPush', { commit: { message: 'm' } }))).toBe(
      'InvalidArgument',
    );
  });

  it('push.commitAndPush refuses an empty message at the boundary', async () => {
    rig = await bootUnit();
    expect(code(await call('push.commitAndPush', { commit: { message: '' } }))).toBe(
      'InvalidArgument',
    );
    expect(rig.calls).toHaveLength(0);
  });
});

describe('clone', () => {
  it('maps every option, needs no repository, and returns the path and kinds', async () => {
    rig = await bootUnit();
    const r = must(
      await rig.client.call('clone.run', {
        url: 'https://example.test/r.git',
        dest: '/work/r',
        depth: 1,
        since: 100,
        singleBranch: true,
        branch: 'main',
        filter: { blobLimitBytes: 1024 },
        sparsePaths: ['src'],
        recurseSubmodules: true,
        noCheckout: true,
        origin: 'up',
        noTags: true,
        lfsSkipSmudge: true,
      }),
    );
    expect(r).toEqual({ path: '/tmp/clone', kinds: ['full'] });
    const [url, dest, opts] = rig.callsTo('clone.clone')[0]?.args ?? [];
    expect(url).toBe('https://example.test/r.git');
    expect(dest).toBe('/work/r');
    expect(opts).toEqual({
      depth: 1,
      since: 100,
      singleBranch: true,
      branch: 'main',
      filter: { blobLimitBytes: 1024 },
      sparsePaths: ['src'],
      recurseSubmodules: true,
      noCheckout: true,
      origin: 'up',
      noTags: true,
      lfsSkipSmudge: true,
    });
  });

  it.each(['relative/dir', './x', '', 'dir'])(
    'refuses the non-absolute destination %j',
    async (dest) => {
      rig = await bootUnit();
      expect(code(await rig.client.call('clone.run', { url: 'https://x.test/r.git', dest }))).toBe(
        'InvalidArgument',
      );
      expect(rig.calls).toHaveLength(0);
    },
  );

  it.each(['--upload-pack=evil', '-oProxyCommand=x', 'https://x.test/\nr'])(
    'refuses the URL %j (argument injection)',
    async (url) => {
      rig = await bootUnit();
      expect(code(await rig.client.call('clone.run', { url, dest: '/work/r' }))).toBe(
        'InvalidArgument',
      );
      expect(rig.calls).toHaveLength(0);
    },
  );

  it('streams network.progress to every connection (no repository to scope to)', async () => {
    rig = await bootUnit({ limits: { progressThrottleMs: 0 } });
    const other = rig.connect();
    const seen: unknown[] = [];
    other.on('network.progress', (e) => seen.push(e));
    rig.script['clone.clone'] = (
      _u: unknown,
      _d: unknown,
      _o: unknown,
      c: { onProgress: (e: unknown) => void },
    ) => {
      c.onProgress({
        kind: 'progress',
        source: 'remote',
        phase: 'receiving',
        title: 'Receiving',
        current: 1,
        total: 2,
        percent: 50,
        bytes: null,
        bytesPerSecond: null,
        done: false,
      });
      return ok({ path: '/work/r', kinds: ['full'] });
    };
    must(
      await rig.client.call(
        'clone.run',
        { url: 'https://x.test/r.git', dest: '/work/r' },
        { correlationId: 'clone-1' },
      ),
    );
    await eventually(() => seen.length === 1);
    expect(seen[0]).toMatchObject({ operation: 'clone', opId: 'clone-1' });
    expect((seen[0] as Record<string, unknown>)['repoId']).toBeUndefined();
  });

  it('cancellation reaches the clone', async () => {
    rig = await bootUnit();
    rig.hold('clone.clone');
    const p = rig.client.call(
      'clone.run',
      { url: 'https://x.test/r.git', dest: '/work/r' },
      { requestId: 'c1' },
    );
    await eventually(() => rig.callsTo('clone.clone').length === 1);
    rig.client.cancel('c1');
    expect(code(await p)).toBe('Cancelled');
    const signal = (rig.callsTo('clone.clone')[0]?.args[3] as { signal: AbortSignal }).signal;
    await eventually(() => signal.aborted);
  });
});

describe('credentials', () => {
  const prompt: AskpassRequest = {
    kind: 'username',
    prompt: "Username for 'https://example.test': ",
    host: 'example.test',
    url: 'https://example.test/r.git',
  };
  const passwordPrompt: AskpassRequest = {
    kind: 'password',
    prompt: "Password for 'https://u@example.test': ",
    host: 'example.test',
    username: 'alice',
  };

  /** Asks like git would, through an operation scope; returns the pending answer. */
  function ask(request: AskpassRequest, repoId?: string, signal = new AbortController().signal) {
    const scope = rig.credentials.scope({
      operation: 'fetch',
      ...(repoId === undefined ? {} : { repoId }),
    });
    return { scope, answer: scope.handler(request, { signal }) };
  }

  it('relays a prompt as credential.requested and correlates credential.respond', async () => {
    rig = await bootUnit();
    const { answer, scope } = ask(prompt, rig.repoId);
    await eventually(() => rig.events.some((e) => e.name === 'credential.requested'));
    const ev = rig.events[0]?.payload as CredentialRequestEvent;
    expect(ev).toMatchObject({
      kind: 'username',
      host: 'example.test',
      operation: 'fetch',
      repoId: rig.repoId,
    });
    expect(rig.credentials.pending()).toHaveLength(1);
    expect(must(await rig.client.call('credential.pending', {}))).toMatchObject({
      requests: [{ requestId: ev.requestId }],
    });
    must(
      await rig.client.call('credential.respond', {
        requestId: ev.requestId,
        answer: { username: 'alice', password: 'fake-pass-one' },
      }),
    );
    const r = await answer;
    expect(r.ok && r.value).toBe('alice');
    await eventually(() => rig.events.some((e) => e.name === 'credential.resolved'));
    expect(rig.events.at(-1)?.payload).toEqual({ requestId: ev.requestId, outcome: 'answered' });
    // The password was carried in the same answer: the password prompt does not ask again.
    const second = await scope.handler(passwordPrompt, { signal: new AbortController().signal });
    expect(second.ok && second.value).toBe('fake-pass-one');
    expect(rig.events.filter((e) => e.name === 'credential.requested')).toHaveLength(1);
  });

  it('never puts the password in events, results or logs', async () => {
    rig = await bootUnit();
    const { answer } = ask(passwordPrompt, rig.repoId);
    await eventually(() => rig.events.length === 1);
    const id = (rig.events[0]?.payload as CredentialRequestEvent).requestId;
    const responded = await rig.client.call('credential.respond', {
      requestId: id,
      answer: { password: 'fake-secret-token-xyz' },
    });
    must(responded);
    await answer;
    await eventually(() => rig.events.some((e) => e.name === 'credential.resolved'));
    expect(JSON.stringify(rig.events)).not.toContain('fake-secret-token-xyz');
    expect(JSON.stringify(responded)).not.toContain('fake-secret-token-xyz');
    expect(JSON.stringify(must(await rig.client.call('credential.pending', {})))).not.toContain(
      'fake-secret-token-xyz',
    );
  });

  it('an unknown or already answered request id is NotFound', async () => {
    rig = await bootUnit();
    expect(
      code(await rig.client.call('credential.respond', { requestId: 'cred-nope', answer: null })),
    ).toBe('NotFound');
    const { answer } = ask(prompt);
    await eventually(() => rig.events.length === 1);
    const id = (rig.events[0]?.payload as CredentialRequestEvent).requestId;
    must(await rig.client.call('credential.respond', { requestId: id, answer: null }));
    await answer;
    expect(code(await rig.client.call('credential.respond', { requestId: id, answer: null }))).toBe(
      'NotFound',
    );
  });

  it('declining resolves the prompt with null and outcome declined', async () => {
    rig = await bootUnit();
    const { answer } = ask(prompt);
    await eventually(() => rig.events.length === 1);
    must(
      await rig.client.call('credential.respond', {
        requestId: (rig.events[0]?.payload as CredentialRequestEvent).requestId,
        answer: null,
      }),
    );
    const r = await answer;
    expect(r).toEqual({ ok: true, value: null });
    await eventually(() => rig.events.some((e) => e.name === 'credential.resolved'));
    expect(rig.events.at(-1)?.payload).toMatchObject({ outcome: 'declined' });
  });

  it('an answer that does not fit the prompt is InvalidArgument and the request stays pending', async () => {
    rig = await bootUnit();
    const { answer } = ask(prompt);
    await eventually(() => rig.events.length === 1);
    const id = (rig.events[0]?.payload as CredentialRequestEvent).requestId;
    expect(
      code(
        await rig.client.call('credential.respond', { requestId: id, answer: { accept: true } }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await rig.client.call('credential.respond', { requestId: id, answer: { password: 'x' } }),
      ),
    ).toBe('InvalidArgument');
    expect(rig.credentials.pending()).toHaveLength(1);
    must(
      await rig.client.call('credential.respond', { requestId: id, answer: { username: 'bob' } }),
    );
    expect(await answer).toEqual({ ok: true, value: 'bob' });
  });

  it('host key confirmation: accept true answers yes, false declines', async () => {
    rig = await bootUnit();
    const hostKey: AskpassRequest = {
      kind: 'hostKey',
      prompt: 'Are you sure you want to continue connecting (yes/no)? ',
      host: 'example.test',
    };
    const a = ask(hostKey);
    await eventually(() => rig.events.length === 1);
    must(
      await rig.client.call('credential.respond', {
        requestId: (rig.events[0]?.payload as CredentialRequestEvent).requestId,
        answer: { accept: true },
      }),
    );
    expect(await a.answer).toEqual({ ok: true, value: 'yes' });
    const b = ask(hostKey);
    await eventually(
      () => rig.events.filter((e) => e.name === 'credential.requested').length === 2,
    );
    const second = rig.events.filter((e) => e.name === 'credential.requested')[1]
      ?.payload as CredentialRequestEvent;
    must(
      await rig.client.call('credential.respond', {
        requestId: second.requestId,
        answer: { accept: false },
      }),
    );
    expect(await b.answer).toEqual({ ok: true, value: null });
  });

  it('control characters in the user name or a newline in the password are refused', async () => {
    rig = await bootUnit();
    const { answer } = ask(passwordPrompt);
    await eventually(() => rig.events.length === 1);
    const id = (rig.events[0]?.payload as CredentialRequestEvent).requestId;
    expect(
      code(
        await rig.client.call('credential.respond', {
          requestId: id,
          answer: { username: 'a\nb', password: 'p' },
        }),
      ),
    ).toBe('InvalidArgument');
    expect(
      code(
        await rig.client.call('credential.respond', {
          requestId: id,
          answer: { password: 'p\nq' },
        }),
      ),
    ).toBe('InvalidArgument');
    expect(rig.credentials.pending()).toHaveLength(1);
    must(
      await rig.client.call('credential.respond', {
        requestId: id,
        answer: { password: 'fine-pass' },
      }),
    );
    expect(await answer).toEqual({ ok: true, value: 'fine-pass' });
  });

  it('an unanswered prompt times out on the clock and is resolved timedOut', async () => {
    rig = await bootUnit();
    const { answer } = ask(prompt);
    await eventually(() => rig.events.length === 1);
    await rig.session.clock.advance(60_001);
    expect(await answer).toEqual({ ok: true, value: null });
    await eventually(() => rig.events.some((e) => e.name === 'credential.resolved'));
    expect(rig.events.at(-1)?.payload).toMatchObject({ outcome: 'timedOut' });
    expect(
      code(
        await rig.client.call('credential.respond', {
          requestId: (rig.events[0]?.payload as CredentialRequestEvent).requestId,
          answer: null,
        }),
      ),
    ).toBe('NotFound');
  });

  it('cancelling the operation resolves the prompt cancelled', async () => {
    rig = await bootUnit();
    const abort = new AbortController();
    const { answer } = ask(prompt, undefined, abort.signal);
    await eventually(() => rig.events.length === 1);
    abort.abort();
    expect(await answer).toEqual({ ok: true, value: null });
    await eventually(() => rig.events.some((e) => e.name === 'credential.resolved'));
    expect(rig.events.at(-1)?.payload).toMatchObject({ outcome: 'cancelled' });
  });

  it('a prompt of a repository reaches only connections watching it; one without a repository reaches all', async () => {
    rig = await bootUnit();
    const other = rig.connect();
    const seen: unknown[] = [];
    other.on('credential.requested', (e) => seen.push(e));
    ask(prompt, rig.repoId);
    await eventually(() => rig.events.length === 1);
    expect(seen).toEqual([]);
    ask({ ...prompt, host: 'other.test' });
    await eventually(() => seen.length === 1);
    expect(rig.events.filter((e) => e.name === 'credential.requested')).toHaveLength(2);
  });

  it('remember: session answers later prompts of the host; forgetSession and forgetAll clear it', async () => {
    rig = await bootUnit();
    const first = ask(prompt);
    await eventually(() => rig.events.length === 1);
    must(
      await rig.client.call('credential.respond', {
        requestId: (rig.events[0]?.payload as CredentialRequestEvent).requestId,
        answer: { username: 'u', password: 'rem-pass-1', remember: 'session' },
      }),
    );
    await first.answer;
    expect(must(await rig.client.call('credential.remembered', {}))).toEqual({
      keys: ['host:example.test'],
    });
    const again = await ask(prompt).answer;
    expect(again).toEqual({ ok: true, value: 'u' });
    expect(rig.events.filter((e) => e.name === 'credential.requested')).toHaveLength(1);
    must(await rig.client.call('credential.forgetSession', { host: 'EXAMPLE.test' }));
    expect(must(await rig.client.call('credential.remembered', {}))).toEqual({ keys: [] });
    // Remember again, then forget everything.
    const third = ask(prompt);
    await eventually(
      () => rig.events.filter((e) => e.name === 'credential.requested').length === 2,
    );
    must(
      await rig.client.call('credential.respond', {
        requestId: (
          rig.events.filter((e) => e.name === 'credential.requested')[1]
            ?.payload as CredentialRequestEvent
        ).requestId,
        answer: { username: 'u', remember: 'session' },
      }),
    );
    await third.answer;
    must(await rig.client.call('credential.forgetAll', {}));
    expect(must(await rig.client.call('credential.remembered', {}))).toEqual({ keys: [] });
  });

  it('the prompt text is redacted in events', async () => {
    rig = await bootUnit();
    ask({
      kind: 'other',
      prompt: 'token for https://me:leakedvalue1@h.test/x: ',
      url: 'https://me:leakedvalue1@h.test/x',
    });
    await eventually(() => rig.events.length === 1);
    expect(JSON.stringify(rig.events)).not.toContain('leakedvalue1');
  });

  it('rejected answers do not register their text for redaction, accepted ones do', async () => {
    rig = await bootUnit();
    const { answer } = ask(passwordPrompt);
    await eventually(() => rig.events.length === 1);
    const id = (rig.events[0]?.payload as CredentialRequestEvent).requestId;
    // A rejected answer (newline in the password) must not mask this text elsewhere.
    await rig.client.call('credential.respond', {
      requestId: id,
      answer: { password: 'junk-unregistered\nx' },
    });
    expect(redactedText('junk-unregistered')).toBe('junk-unregistered');
    must(
      await rig.client.call('credential.respond', {
        requestId: id,
        answer: { password: 'accepted-registered-pw' },
      }),
    );
    await answer;
    expect(redactedText('see accepted-registered-pw')).not.toContain('accepted-registered-pw');
  });

  it('a password registered as Secret is masked in later error texts', async () => {
    rig = await bootUnit();
    secret('registered-fake-pw-1');
    rig.script['fetch.fetch'] = () =>
      err(
        AppError.create({
          code: 'AuthFailed',
          message: { key: 'k', fallback: 'bad registered-fake-pw-1' },
        }),
      );
    expect(JSON.stringify(await call('fetch.run'))).not.toContain('registered-fake-pw-1');
  });

  it.each([
    { requestId: '' },
    { requestId: 'has space' },
    { requestId: 'x'.repeat(129) },
    { requestId: 'ok', answer: { password: 'x'.repeat(8193) } },
    { requestId: 'ok', answer: { unknown: 1 } },
    { requestId: 'ok', answer: undefined },
  ])('refuses the malformed respond %j', async (params) => {
    rig = await bootUnit();
    expect(
      code(await rig.client.call('credential.respond', { answer: null, ...params } as never)),
    ).toBe('InvalidArgument');
  });
});

describe('proxy and LFS', () => {
  it('proxy.get is null until set; proxy.set passes settings and null clears', async () => {
    rig = await bootUnit();
    expect(must(await rig.client.call('proxy.get', {}))).toEqual({ settings: null });
    rig.script['proxy.current'] = () => ({
      url: 'http://proxy.test:3128',
      noProxy: 'localhost',
      caInfo: '/etc/ca.pem',
    });
    expect(must(await rig.client.call('proxy.get', {}))).toEqual({
      settings: { url: 'http://proxy.test:3128', noProxy: 'localhost', caInfo: '/etc/ca.pem' },
    });
    must(await rig.client.call('proxy.set', { settings: { url: 'http://proxy.test:3128' } }));
    must(await rig.client.call('proxy.set', { settings: null }));
    expect(rig.callsTo('proxy.configure').map((c) => c.args[0])).toEqual([
      { url: 'http://proxy.test:3128' },
      null,
    ]);
  });

  it('proxy.set surfaces the service validation error', async () => {
    rig = await bootUnit();
    rig.script['proxy.configure'] = () =>
      err(AppError.create({ code: 'InvalidArgument', message: { key: 'k', fallback: 'bad' } }));
    expect(code(await rig.client.call('proxy.set', { settings: { url: 'http://u:p@h' } }))).toBe(
      'InvalidArgument',
    );
  });

  it('proxy.get redacts credentials in the URL', async () => {
    rig = await bootUnit();
    rig.script['proxy.current'] = () => ({ url: 'http://me:proxypass99@proxy.test:3128' });
    expect(JSON.stringify(must(await rig.client.call('proxy.get', {})))).not.toContain(
      'proxypass99',
    );
  });

  it('proxy.readConfig and proxy.writeConfig map scope and values', async () => {
    rig = await bootUnit();
    expect(must(await call('proxy.readConfig'))).toEqual({ proxy: null, caInfo: null });
    must(
      await call('proxy.writeConfig', {
        proxy: 'http://p.test:8080',
        caInfo: null,
        scope: 'local',
      }),
    );
    const args = rig.callsTo('proxy.write')[0]?.args;
    expect(args?.[1]).toEqual({ proxy: 'http://p.test:8080', caInfo: null });
    expect(args?.[2]).toBe('local');
    expect(code(await call('proxy.writeConfig', { scope: 'system' }))).toBe('InvalidArgument');
  });

  it('lfs.status, track and untrack', async () => {
    rig = await bootUnit();
    expect(must(await call('lfs.status'))).toEqual({
      installed: true,
      tracked: false,
      patterns: [],
    });
    expect(must(await call('lfs.track', { patterns: ['*.psd'] }))).toEqual({ added: ['*.psd'] });
    expect(must(await call('lfs.untrack', { patterns: ['*.psd'] }))).toEqual({
      removed: ['*.psd'],
    });
    expect(rig.callsTo('lfs.track')[0]?.args[1]).toEqual(['*.psd']);
    expect(code(await call('lfs.track', { patterns: [] }))).toBe('InvalidArgument');
    expect(code(await call('lfs.track', { patterns: ['a\nb'] }))).toBe('InvalidArgument');
  });
});

describe('lifecycle', () => {
  it('releases every service subscription when the server is disposed', async () => {
    rig = await bootUnit();
    expect(rig.credentials.events.size).toBeGreaterThan(0);
    expect(rig.autoFetchEvents.size).toBeGreaterThan(0);
    await rig.server.dispose();
    expect(rig.credentials.events.size).toBe(0);
    expect(rig.autoFetchEvents.size).toBe(0);
  });
});
