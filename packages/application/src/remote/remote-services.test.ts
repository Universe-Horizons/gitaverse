import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { z } from 'zod';

import { ok } from '@git-averse/kernel';

import type { CommandHandler } from '../commands/index.js';

import {
  FakeAskpass,
  RemoteWorld,
  codeOf,
  servicesOf,
  value,
  worldHarness,
  type WorldHarness,
} from './__fixtures__/world.js';
import type { ProgressEvent } from './ports.js';
import type { RemoteServices } from './remote-services.js';

import { remoteCommandKinds } from './index.js';

let h: WorldHarness;
let s: RemoteServices;

/** A stand-in `commit` handler over the fake repository (FakeGit has no commit port). */
function commitHandler(world: RemoteWorld): CommandHandler {
  return {
    type: 'commit',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema: z.object({ message: z.string() }).passthrough(),
    describe: () => ({ key: 'commit', fallback: 'Commit' }),
    touches: () => ['refs', 'head', 'index'],
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    preconditions: () => Promise.resolve(ok([])),
    execute: (_ctx, p) => {
      const message = (p as { message: string }).message;
      if (message === '') {
        return Promise.resolve({
          ok: false as const,
          error: { code: 'NothingToCommit', message: { key: 'n', fallback: 'n' } } as never,
        });
      }
      return Promise.resolve(ok(world.local.commitFiles({ 'c.txt': message }, message)));
    },
  };
}

beforeEach(async () => {
  h = await worldHarness(new RemoteWorld());
  s = servicesOf(h);
  h.registry.register(commitHandler(h.world));
});
afterEach(async () => {
  s.dispose();
  await h.dispose();
});

describe('createRemoteServices', () => {
  it('registers one handler per remote command kind', () => {
    expect(s.handlers.map((x) => x.type).sort()).toEqual([...remoteCommandKinds].sort());
    expect(
      s.handlers
        .filter((x) => x.kind === 'network')
        .map((x) => x.type)
        .sort(),
    ).toEqual(['fetch', 'pull', 'push', 'push.delete', 'push.tags']);
    expect(
      s.handlers
        .filter((x) => x.cancellable === 'kill')
        .map((x) => x.type)
        .sort(),
    ).toEqual(['pull', 'push', 'push.delete', 'push.tags']);
  });

  it('dispose stops auto-fetch and declines pending prompts (idempotent)', async () => {
    h.world.tracked();
    value(s.autoFetch.configure(h.session, { intervalMin: 1 }));
    s.dispose();
    s.dispose();
    expect(s.autoFetch.status(h.session)).toBeUndefined();
    await h.clock.advance(5 * 60_000);
    expect(h.world.calls.filter((c) => c.method === 'fetch')).toHaveLength(0);
  });

  it('auto-fetch goes through the fetch service (background, not journaled)', async () => {
    h.world.tracked();
    const r = h.world.remotes.get('origin');
    r?.refs.set(
      'refs/heads/main',
      h.world.commit([r.refs.get('refs/heads/main') ?? h.world.commit()]),
    );
    value(s.autoFetch.configure(h.session, { intervalMin: 1, immediate: true }));
    await h.clock.advance(0);
    await new Promise((x) => setTimeout(x, 5));
    const call = h.world.calls.find((c) => c.method === 'fetch');
    expect(call?.options?.priority).toBe('background');
    expect(value(await h.journal.load(h.session))).toEqual([]);
  });
});

describe('commitAndPush (F-052)', () => {
  it('commits then pushes (completed)', async () => {
    h.world.tracked();
    const r = value(await s.commitAndPush(h.session, { message: 'work' }));
    expect(r.status).toBe('completed');
    expect(r.steps.map((x) => [x.name, x.status])).toEqual([
      ['commit', 'ok'],
      ['push', 'ok'],
    ]);
    expect(h.world.remotes.get('origin')?.refs.get('refs/heads/main')).toBe(
      h.world.local.headOid(),
    );
  });

  it('a failed push leaves the local commit journaled and undoable (partial)', async () => {
    const base = h.world.tracked();
    h.world.failNext('push', 'AuthFailed');
    const r = value(await s.commitAndPush(h.session, { message: 'work' }, {}, { opId: 'cp-1' }));
    expect(r.status).toBe('partial');
    const [commit, push] = r.steps;
    expect(commit).toMatchObject({ name: 'commit', status: 'ok' });
    expect(push?.status).toBe('failed');
    expect(push?.status === 'failed' && push.error.code).toBe('AuthFailed');
    const committed = h.world.local.headOid();
    expect(committed).not.toBe(base);
    const journal = value(await h.journal.load(h.session));
    expect(journal.map((e) => [e.type, e.status, e.id])).toEqual([['commit', 'done', 'cp-1']]);
    expect(h.world.remotes.get('origin')?.refs.get('refs/heads/main')).toBe(base);
    value(await h.undo());
    expect(h.world.local.headOid()).toBe(base);
  });

  it('a failed commit pushes nothing and returns the commit error', async () => {
    h.world.tracked();
    expect(codeOf(await s.commitAndPush(h.session, { message: '' }))).toBe('NothingToCommit');
    expect(h.world.calls.filter((c) => c.method === 'push')).toHaveLength(0);
  });

  it('a non-fast-forward push keeps the commit and carries the lease suggestion', async () => {
    const base = h.world.tracked();
    h.world.remotes.get('origin')?.refs.set('refs/heads/main', h.world.commit([base]));
    const r = value(await s.commitAndPush(h.session, { message: 'work' }));
    const push = r.steps[1];
    expect(push?.status === 'failed' && push.error.details['suggestion']).toBe('forceWithLease');
  });
});

describe('CloneService', () => {
  it('clones with options, progress and an askpass session', async () => {
    const askpass = new FakeAskpass();
    const h2 = await worldHarness();
    const s2 = servicesOf(h2, { askpass });
    try {
      const seen: ProgressEvent[] = [];
      const r = value(
        await s2.clone.clone(
          'https://example.test/repo.git',
          '/work/repo',
          { depth: 1, filter: 'blob:none', sparsePaths: ['src'] },
          { onProgress: (e) => seen.push(e) },
        ),
      );
      expect(r).toEqual({ path: '/work/repo', kinds: ['shallow'] });
      expect(seen).toEqual(h2.world.progress);
      const call = h2.world.calls.find((c) => c.method === 'clone');
      expect(call?.args).toEqual([
        'https://example.test/repo.git',
        '/work/repo',
        { depth: 1, filter: 'blob:none', sparsePaths: ['src'] },
      ]);
      expect(call?.options?.askpass).toBeDefined();
      expect(askpass.released).toBe(1);
    } finally {
      s2.dispose();
      await h2.dispose();
    }
  });

  it.each([
    ['', '/d'],
    ['-u evil', '/d'],
    ['https://x.test/r\n', '/d'],
    ['https://x.test/r', 'relative/dir'],
    ['https://x.test/r', '/d\u0000x'],
  ])('refuses url %j / dest %j', async (url, dest) => {
    expect(codeOf(await s.clone.clone(url, dest))).toBe('InvalidArgument');
    expect(h.world.calls).toHaveLength(0);
  });

  it.each([
    [{ depth: 0 }, 'depth'],
    [{ depth: 2.5 }, 'depth'],
    [{ since: -1 }, 'since'],
    [{ origin: 'a b' }, 'origin'],
    [{ branch: '' }, 'branch'],
    [{ branch: '--upload-pack=x' }, 'branch'],
    [{ filter: { blobLimitBytes: -1 } }, 'filter'],
    [{ bare: true, sparsePaths: ['src'] }, 'sparsePaths'],
  ])('refuses clone options %j', async (opts, option) => {
    const r = await s.clone.clone('https://x.test/r', '/d', opts);
    expect(codeOf(r)).toBe('InvalidArgument');
    expect(!r.ok && r.error.details['option']).toBe(option);
  });

  it('accepts Windows destinations and valid options', async () => {
    value(await s.clone.clone('https://x.test/r', 'C:\\work\\r', { since: 0, origin: 'up' }));
    value(
      await s.clone.clone('https://x.test/r', '\\\\server\\share\\r', {
        filter: { blobLimitBytes: 10 },
      }),
    );
  });

  it('returns clone failures', async () => {
    h.world.failNext('clone', 'PreconditionFailed');
    expect(codeOf(await s.clone.clone('https://x.test/r', '/d'))).toBe('PreconditionFailed');
  });
});
