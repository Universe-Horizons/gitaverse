/** Event bridging: settings, profiles, workspaces, notifications and the terminal's binary frames. */
import { afterEach, describe, expect, it, vi } from 'vitest';

import type { EventSink } from '@git-averse/api';
import { AppError, EventBus } from '@git-averse/kernel';

import { bootUnit, must, settle, type Received, type UnitRig } from './__fixtures__/unit-rig.js';
import { bridgeEvents } from './methods.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

const named = (events: readonly Received[], name: string) => events.filter((e) => e.name === name);
const dec = new TextDecoder();

describe('settings, profile, workspace and notification events', () => {
  it('settings.changed names the scope and keys; repository changes carry the repoId', async () => {
    rig = await bootUnit();
    const { client, repoId } = rig;
    must(await client.call('settings.set', { key: 'ui.theme', value: 'light' }));
    must(
      await client.call('settings.set', { key: 'tools.editor', value: { preset: 'vim' }, repoId }),
    );
    await settle();
    const ev = named(rig.events, 'settings.changed').map((e) => e.payload);
    expect(ev).toContainEqual({ scope: 'app', keys: ['ui.theme'] });
    expect(ev).toContainEqual({ scope: 'repo', keys: ['tools.editor'], repoId });
  });

  it('keybinding changes are announced', async () => {
    rig = await bootUnit();
    must(
      await rig.client.call('keybindings.setUser', {
        entries: [{ key: 'ctrl+alt+shift+q', command: 'app.test' }],
      }),
    );
    await settle();
    expect(
      named(rig.events, 'settings.changed').map((e) => (e.payload as { scope: string }).scope),
    ).toContain('keybindings');
  });

  it('reach connections that did not open the repository', async () => {
    rig = await bootUnit();
    const other = rig.connect();
    must(await rig.client.call('settings.set', { key: 'ui.avatars', value: 'initials' }));
    await settle();
    expect(named(other.events, 'settings.changed')).toHaveLength(1);
  });

  it('profile.changed for create, update, switch and remove', async () => {
    rig = await bootUnit();
    const { client } = rig;
    const p = must(await client.call('profiles.create', { name: 'P' }));
    must(await client.call('profiles.update', { id: p.id, patch: { gitconfigSync: false } }));
    must(await client.call('profiles.switch', { id: p.id }));
    const first = must(await client.call('profiles.list', {})).profiles[0];
    must(await client.call('profiles.switch', { id: first?.id ?? '' }));
    must(await client.call('profiles.remove', { id: p.id }));
    await settle();
    const kinds = named(rig.events, 'profile.changed').map(
      (e) => (e.payload as { kind: string }).kind,
    );
    expect(kinds).toEqual(expect.arrayContaining(['created', 'updated', 'switched', 'removed']));
  });

  it('workspaces.changed and bulk progress', async () => {
    rig = await bootUnit();
    const { client } = rig;
    rig.fs.seed({ '/w/a/.git/HEAD': 'ref: refs/heads/main\n' });
    const w = must(await client.call('workspaces.create', { name: 'W' }));
    must(await client.call('workspaces.addRepo', { workspaceId: w.id, path: '/w/a' }));
    must(await client.call('workspaces.bulk', { action: 'fetch', workspaceId: w.id }));
    await settle();
    const changed = named(rig.events, 'workspaces.changed').map((e) => e.payload);
    expect(changed).toContainEqual({ reason: 'created', workspaceId: w.id });
    expect(changed.some((c) => (c as { reason: string }).reason === 'repos')).toBe(true);
    const progress = named(rig.events, 'workspaces.bulkProgress').map(
      (e) => e.payload as Record<string, unknown>,
    );
    expect(progress.map((p) => p['state'])).toEqual(['started', 'finished']);
    expect(progress[1]).toMatchObject({
      action: 'fetch',
      workspaceId: w.id,
      status: 'ok',
      done: 1,
      total: 1,
      path: '/w/a',
    });
  });

  it('notification.delivered carries the policy outcome and redacts secrets', async () => {
    rig = await bootUnit();
    must(
      await rig.client.call('notifications.notify', {
        severity: 'error',
        source: 'remote.push',
        title: { key: 'push.failed', fallback: 'Push failed' },
        message: {
          key: 'push.failed.detail',
          fallback: 'Could not push to https://user:hunter2@example.test/r.git',
          params: { url: 'https://user:hunter2@example.test/r.git', n: 2 },
        },
        data: { repo: '/w/a' },
      }),
    );
    await settle();
    const [e] = named(rig.events, 'notification.delivered');
    expect(e?.payload).toMatchObject({
      severity: 'error',
      source: 'remote.push',
      route: 'both',
      position: 'bottom-right',
      title: { key: 'push.failed', fallback: 'Push failed' },
      data: { repo: '/w/a' },
      suppressedRepeats: 0,
    });
    expect(JSON.stringify(e?.payload)).not.toContain('hunter2');
  });

  it('a suppressed notification raises no event', async () => {
    rig = await bootUnit();
    must(await rig.client.call('settings.set', { key: 'notifications.enabled', value: false }));
    must(
      await rig.client.call('notifications.notify', {
        severity: 'info',
        source: 'x',
        message: { key: 'a', fallback: 'b' },
      }),
    );
    await settle();
    expect(named(rig.events, 'notification.delivered')).toHaveLength(0);
  });
});

describe('terminal events', () => {
  it('opened, data as binary frames with offsets, cwd, resized, exited, closed', async () => {
    rig = await bootUnit();
    const { client, repoId } = rig;
    const t = must(await client.call('terminal.open', { repoId }));
    rig.pty.last.emit('héllo ');
    rig.pty.last.emit('日本語 🎉\r\n');
    rig.pty.last.emit('\u001b]7;file://host/tmp/work%20dir\u0007');
    must(await client.call('terminal.resize', { id: t.id, cols: 90, rows: 20 }));
    rig.pty.last.end({ exitCode: 2 });
    await settle();
    must(await client.call('terminal.close', { id: t.id }));
    await settle();

    const ev = rig.events;
    expect(named(ev, 'terminal.opened')[0]?.payload).toMatchObject({ info: { id: t.id, repoId } });

    const data = named(ev, 'terminal.data').map(
      (e) => e.payload as { repoId: string; id: string; data: Uint8Array; offset: number },
    );
    expect(data.length).toBeGreaterThanOrEqual(2);
    for (const d of data) {
      expect(d.data).toBeInstanceOf(Uint8Array);
      expect(d).toMatchObject({ repoId, id: t.id });
    }
    expect(dec.decode(data[0]?.data)).toBe('héllo ');
    expect(data[0]?.offset).toBe(0);
    expect(dec.decode(data[1]?.data)).toBe('日本語 🎉\r\n');
    expect(data[1]?.offset).toBe('héllo '.length);

    expect(named(ev, 'terminal.cwd')[0]?.payload).toMatchObject({
      repoId,
      id: t.id,
      cwd: '/tmp/work dir',
    });
    expect(named(ev, 'terminal.resized')[0]?.payload).toEqual({
      repoId,
      id: t.id,
      cols: 90,
      rows: 20,
    });
    expect(named(ev, 'terminal.exited')[0]?.payload).toEqual({
      repoId,
      id: t.id,
      exit: { exitCode: 2 },
    });
    expect(named(ev, 'terminal.closed')[0]?.payload).toEqual({
      repoId,
      id: t.id,
      reason: 'requested',
    });
    // Order of the lifecycle.
    const order = ev.map((e) => e.name).filter((n) => n.startsWith('terminal.'));
    expect(order.indexOf('terminal.opened')).toBeLessThan(order.indexOf('terminal.exited'));
    expect(order.indexOf('terminal.exited')).toBeLessThan(order.indexOf('terminal.closed'));
  });

  it('replay plus live events join without a gap or overlap', async () => {
    rig = await bootUnit();
    const t = must(await rig.client.call('terminal.open', { repoId: rig.repoId }));
    rig.pty.last.emit('one ');
    const replay = must(await rig.client.call('terminal.replay', { id: t.id }));
    rig.pty.last.emit('two ');
    await settle();
    const live = named(rig.events, 'terminal.data')
      .map((e) => e.payload as { data: Uint8Array; offset: number })
      .filter((d) => d.offset >= replay.offset);
    expect(dec.decode(replay.data) + live.map((d) => dec.decode(d.data)).join('')).toBe('one two ');
  });

  it('terminal events go only to connections watching the terminal repository', async () => {
    rig = await bootUnit();
    const other = rig.connect();
    must(await rig.client.call('terminal.open', { repoId: rig.repoId }));
    rig.pty.last.emit('secret output');
    await settle();
    expect(named(rig.events, 'terminal.data')).toHaveLength(1);
    expect(named(other.events, 'terminal.opened')).toHaveLength(0);
    expect(named(other.events, 'terminal.data')).toHaveLength(0);
  });

  it('closing the repository closes its terminals and announces the reason', async () => {
    rig = await bootUnit();
    const t = must(await rig.client.call('terminal.open', { repoId: rig.repoId }));
    rig.services.terminal.watchRegistry(rig.session.registry);
    // A second connection watches the repository too; the closing one stops watching it.
    const watcher = rig.connect();
    must(await watcher.client.call('repos.open', { path: '/repo' }));
    must(await rig.client.call('repos.close', { repoId: rig.repoId }));
    await vi.waitFor(() => {
      expect(named(watcher.events, 'terminal.closed').length).toBeGreaterThan(0);
    });
    expect(named(watcher.events, 'terminal.closed')[0]?.payload).toMatchObject({
      id: t.id,
      reason: 'sessionClosed',
    });
  });

  it('a large burst of output is delivered completely and in order', async () => {
    rig = await bootUnit();
    must(await rig.client.call('terminal.open', { repoId: rig.repoId }));
    const chunks = Array.from({ length: 300 }, (_, i) => `line ${String(i)} ü\r\n`);
    for (const c of chunks) rig.pty.last.emit(c);
    await settle();
    const got = named(rig.events, 'terminal.data').map((e) =>
      dec.decode((e.payload as { data: Uint8Array }).data),
    );
    expect(got.join('')).toBe(chunks.join(''));
  });
});

describe('lifecycle of the bridge', () => {
  it('disposing the server releases every service subscription', async () => {
    rig = await bootUnit();
    const s = rig.services;
    expect(s.terminal.events.size).toBeGreaterThan(0);
    expect(s.settings.events.size).toBeGreaterThan(0);
    expect(s.notifications.events.size).toBeGreaterThan(0);
    await rig.server.dispose();
    expect(s.terminal.events.size).toBe(0);
    expect(s.settings.events.size).toBe(0);
    expect(s.profiles.events.size).toBe(0);
    expect(s.workspaces.events.size).toBe(0);
    expect(s.notifications.events.size).toBe(0);
  });

  it('a sink that throws is logged and never reaches the service', () => {
    const settings = {
      events: new EventBus<{ 'settings.changed': { scope: 'app'; keys: string[] } }>(),
    };
    const logged: unknown[] = [];
    const sink: EventSink = {
      emit: () => {
        throw new Error('boom');
      },
    };
    const release = bridgeEvents(
      {
        services: { settings } as never,
        sessions: { list: () => [], get: () => undefined, events: new EventBus() as never },
        logger: { error: (m: string, d?: unknown) => logged.push([m, d]) },
      },
      sink,
    );
    expect(() => {
      settings.events.emit('settings.changed', { scope: 'app', keys: ['ui.theme'] });
    }).not.toThrow();
    expect(logged).toHaveLength(1);
    release.release();
    expect(settings.events.size).toBe(0);
  });

  it('a terminal opened before the bridge started is scoped through the service', () => {
    const events = new EventBus<Record<string, never>>() as unknown as EventBus<{
      'terminal.data': { id: string; data: string; offset: number };
    }>;
    const emitted: { event: string; payload: unknown; scope: unknown }[] = [];
    const sink: EventSink = {
      emit: (event, payload, scope) => emitted.push({ event, payload, scope }),
    };
    const release = bridgeEvents(
      {
        services: {
          terminal: { events, get: (id: string) => (id === 't1' ? { repoId: 'r-1' } : undefined) },
        } as never,
        sessions: { list: () => [], get: () => undefined, events: new EventBus() as never },
      },
      sink,
    );
    events.emit('terminal.data', { id: 't1', data: 'x', offset: 0 });
    events.emit('terminal.data', { id: 'ghost', data: 'y', offset: 0 });
    expect(emitted).toHaveLength(1);
    expect(emitted[0]?.scope).toEqual({ repoId: 'r-1' });
    release.release();
  });

  it('terminal output is never written to the log', async () => {
    rig = await bootUnit();
    must(await rig.client.call('terminal.open', { repoId: rig.repoId }));
    rig.pty.last.emit('TOP-SECRET-OUTPUT');
    await settle();
    expect(JSON.stringify(rig.logger.records)).not.toContain('TOP-SECRET-OUTPUT');
  });

  it('an error type survives: AppError codes of the services are kept', () => {
    expect(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'f' } }).code).toBe('Io');
  });
});
