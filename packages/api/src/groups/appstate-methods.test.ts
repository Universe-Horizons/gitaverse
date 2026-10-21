import { afterEach, describe, expect, it } from 'vitest';

import { AppStateService } from '@git-averse/application';
import { FakeClock, InMemoryDocumentStore, RecordingLogger } from '@git-averse/testing';

import { flush } from '../__fixtures__/harness.js';
import { ApiClient } from '../client.js';
import { defaultApiLimits } from '../method-group.js';
import type { ApiEvents } from '../schemas/methods.js';
import { ApiServer } from '../server.js';
import { InProcessTransport } from '../transports/in-process.js';

import { appStateMethodNames, appStateMethods } from './appstate-methods.js';

const cleanup: (() => unknown)[] = [];
afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});

function setup() {
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const store = new InMemoryDocumentStore();
  const appState = new AppStateService(store, clock, logger);
  const server = new ApiServer({
    groups: [appStateMethods({ appState })],
    logger,
    clock,
    limits: defaultApiLimits,
  });
  const [c, t] = InProcessTransport.pair();
  server.attach(t);
  const client = new ApiClient(c);
  cleanup.push(async () => {
    client.dispose();
    await server.dispose();
    appState.dispose();
  });
  return { client, appState, server, clock, store };
}

function must<T>(r: { ok: true; value: T } | { ok: false; error: { code: string } }): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}`);
  return r.value;
}

describe('app-state group', () => {
  it('registers exactly its methods and event', () => {
    const { server } = setup();
    expect(server.methodNames).toEqual([...appStateMethodNames].sort());
    expect(server.eventNames).toEqual(['appstate.changed']);
  });

  it('recents: touch, markMissing, remove (paths with spaces, Windows paths)', async () => {
    const { client, clock } = setup();
    await clock.advance(1000);
    expect(
      must(
        await client.call('appstate.set', {
          key: 'recents',
          op: 'touch',
          path: '/home/zoë/my repo',
          alias: 'mine',
        }),
      ),
    ).toBeNull();
    must(
      await client.call('appstate.set', {
        key: 'recents',
        op: 'touch',
        path: 'C:\\Users\\Zoë\\repo',
      }),
    );
    must(
      await client.call('appstate.set', {
        key: 'recents',
        op: 'markMissing',
        path: 'C:\\Users\\Zoë\\repo',
      }),
    );
    const recents = must(await client.call('appstate.get', { key: 'recents' }));
    expect(recents.key).toBe('recents');
    if (recents.key !== 'recents') return;
    expect(recents.value.map((r) => [r.path, r.missing])).toEqual([
      ['C:\\Users\\Zoë\\repo', true],
      ['/home/zoë/my repo', false],
    ]);
    expect(recents.value[1]?.alias).toBe('mine');
    must(
      await client.call('appstate.set', {
        key: 'recents',
        op: 'remove',
        path: '/home/zoë/my repo',
      }),
    );
    const after = must(await client.call('appstate.get', { key: 'recents' }));
    expect(after.key === 'recents' && after.value).toHaveLength(1);
  });

  it('favourites: add and remove', async () => {
    const { client } = setup();
    must(await client.call('appstate.set', { key: 'favourites', op: 'add', path: '/a' }));
    must(await client.call('appstate.set', { key: 'favourites', op: 'add', path: '/b' }));
    must(await client.call('appstate.set', { key: 'favourites', op: 'remove', path: '/a' }));
    const fav = must(await client.call('appstate.get', { key: 'favourites' }));
    expect(fav.key === 'favourites' && fav.value.map((f) => f.path)).toEqual(['/b']);
  });

  it('tabs: set and get', async () => {
    const { client } = setup();
    must(
      await client.call('appstate.set', {
        key: 'tabs',
        op: 'set',
        tabs: [
          { repoPath: '/b', order: 1 },
          { repoPath: '/a', alias: 'A', order: 0, worktreeGroup: '/a' },
        ],
      }),
    );
    const tabs = must(await client.call('appstate.get', { key: 'tabs' }));
    expect(tabs.key === 'tabs' && tabs.value.map((t) => t.repoPath)).toEqual(['/a', '/b']);
  });

  it('repoUi: defaults, update with filters, invalid values', async () => {
    const { client } = setup();
    const defaults = must(await client.call('appstate.get', { key: 'repoUi', repoKey: '/repo' }));
    expect(defaults).toMatchObject({
      key: 'repoUi',
      repoKey: '/repo',
      value: { initialCommitLimit: 2000 },
    });
    must(
      await client.call('appstate.set', {
        key: 'repoUi',
        op: 'update',
        repoKey: '/repo',
        patch: {
          filters: { hidden: ['refs/heads/old'], soloed: [], hideTags: true, authors: ['Zoë'] },
          initialCommitLimit: 5000,
          hiddenRefs: ['refs/heads/old'],
          soloedRefs: [],
          graphColumns: [{ id: 'graph', visible: true, width: 120 }],
        },
      }),
    );
    const updated = must(await client.call('appstate.get', { key: 'repoUi', repoKey: '/repo' }));
    expect(updated).toMatchObject({
      value: {
        initialCommitLimit: 5000,
        filters: { hidden: ['refs/heads/old'], hideTags: true, authors: ['Zoë'] },
        graphColumns: [{ id: 'graph', width: 120 }],
      },
    });
    expect(
      await client.call('appstate.set', {
        key: 'repoUi',
        op: 'update',
        repoKey: '/repo',
        patch: { initialCommitLimit: 3 },
      }),
    ).toMatchObject({ ok: false, error: { code: 'InvalidArgument' } });
    expect(
      await client.call('appstate.set', {
        key: 'repoUi',
        op: 'update',
        repoKey: '/repo',
        patch: { filters: { hidden: ['bad..ref'] } },
      }),
    ).toMatchObject({ ok: false, error: { code: 'InvalidArgument' } });
  });

  it('rejects unknown keys and operations', async () => {
    const { client } = setup();
    // Deliberately malformed parameters, as a buggy or hostile client could send them.
    const raw = client as unknown as ApiClient<{
      'appstate.set': { params: unknown; result: null };
      'appstate.get': { params: unknown; result: unknown };
    }>;
    expect(await raw.call('appstate.set', { key: 'recents', op: 'add', path: '/x' })).toMatchObject(
      {
        ok: false,
        error: { code: 'InvalidArgument' },
      },
    );
    expect(await raw.call('appstate.get', { key: 'secrets' })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['key'] } },
    });
    expect(await raw.call('appstate.get', { key: 'repoUi' })).toMatchObject({
      ok: false,
      error: { code: 'InvalidArgument', details: { fields: ['repoKey'] } },
    });
  });

  it('forwards appstate.changed', async () => {
    const { client } = setup();
    const got: ApiEvents['appstate.changed'][] = [];
    client.on('appstate.changed', (e) => got.push(e));
    must(await client.call('appstate.set', { key: 'favourites', op: 'add', path: '/fav' }));
    await flush();
    expect(got).toEqual([{ keys: ['favourites'] }]);
  });
});
