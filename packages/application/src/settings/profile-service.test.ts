import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';
import { InMemoryDocumentStore } from '@git-averse/testing';

import {
  FakeGitConfig,
  FakeTabs,
  errorCode,
  settingsHarness,
  settle,
  value,
} from './__fixtures__/harness.js';
import { ProfileService, type ProfileEvents } from './profile-service.js';
import { DEFAULT_PROFILE_ID, MAX_PROFILES, ProfileBuilder } from './profiles.js';

async function make(
  opts: { tabs?: FakeTabs; git?: FakeGitConfig; store?: InMemoryDocumentStore } = {},
) {
  const h = settingsHarness(opts.store === undefined ? {} : { store: opts.store });
  await h.settings.load();
  const tabs = opts.tabs ?? new FakeTabs();
  const git = opts.git ?? new FakeGitConfig();
  const profiles = new ProfileService({
    store: h.store,
    clock: h.clock,
    logger: h.logger,
    tabs,
    settings: h.settings,
    gitConfig: git,
  });
  expect((await profiles.load()).ok).toBe(true);
  const events: ProfileEvents['profile.changed'][] = [];
  profiles.events.on('profile.changed', (e) => events.push(e));
  return { ...h, tabs, git, profiles, events };
}

const tab = (repoPath: string, order = 0) => ({ repoPath, order });
const work = () =>
  new ProfileBuilder('Work')
    .identity({ name: 'Ada Lovelace', email: 'ada@work.example', signingKey: 'WORKKEY' })
    .integration('github', 'acct-1')
    .preference('ui.theme', 'light')
    .preference('tools.editor', { preset: 'vscode' })
    .build();

describe('load', () => {
  it('creates the default profile once', async () => {
    const t = await make();
    expect(t.profiles.list().map((p) => p.id)).toEqual([DEFAULT_PROFILE_ID]);
    expect(t.profiles.active()?.name).toBe('Default');
    expect(t.profiles.active()?.avatar).toEqual({ kind: 'initials' });
    const again = new ProfileService({
      store: t.store,
      clock: t.clock,
      logger: t.logger,
      tabs: t.tabs,
    });
    await again.load();
    expect(again.list()).toHaveLength(1);
    expect(t.store.writes.filter((w) => w.name === 'settings/profiles')).toHaveLength(1);
  });

  it('applies the active profile preferences as the settings layer', async () => {
    const t = await make();
    value(await t.profiles.create(work()));
    value(await t.profiles.switch('work'));
    const again = settingsHarness({ store: t.store });
    await again.settings.load();
    const p = new ProfileService({
      store: t.store,
      clock: t.clock,
      logger: t.logger,
      tabs: new FakeTabs(),
      settings: again.settings,
    });
    await p.load();
    expect(again.settings.getResolved('ui.theme')).toEqual({ value: 'light', origin: 'profile' });
  });

  it('reports a corrupt document and keeps working', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange('settings/profiles', {
      schemaVersion: 1,
      activeId: 3,
      profiles: 'x',
    });
    const h = settingsHarness({ store });
    const p = new ProfileService({ store, clock: h.clock, logger: h.logger, tabs: new FakeTabs() });
    const r = await p.load();
    expect(errorCode(r)).toBe('ParseError');
    expect(p.list().length).toBe(1);
  });

  it('does not overwrite a document from a newer version', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange('settings/profiles', {
      schemaVersion: 5,
      activeId: 'x',
      profiles: [],
    });
    const h = settingsHarness({ store });
    const p = new ProfileService({ store, clock: h.clock, logger: h.logger, tabs: new FakeTabs() });
    expect(errorCode(await p.load())).toBe('Unsupported');
    expect(store.version('settings/profiles')).toBe(1);
  });

  it('propagates Io and is cancellable', async () => {
    const h = settingsHarness();
    const p = new ProfileService({
      store: h.store,
      clock: h.clock,
      logger: h.logger,
      tabs: new FakeTabs(),
    });
    h.store.failNext('read', 'Io');
    expect(errorCode(await p.load())).toBe('Io');
    const c = new AbortController();
    c.abort();
    expect(errorCode(await p.load({ signal: c.signal }))).toBe('Cancelled');
  });
});

describe('create', () => {
  it('stores a full profile and derives the id from the name', async () => {
    const t = await make();
    const p = value(await t.profiles.create(work()));
    expect(p).toMatchObject({
      id: 'work',
      name: 'Work',
      gitconfigSync: false,
      tabs: [],
      identity: { name: 'Ada Lovelace', email: 'ada@work.example', signingKey: 'WORKKEY' },
      integrations: [{ provider: 'github', accountId: 'acct-1' }],
    });
    expect(p.preferences).toEqual({ 'ui.theme': 'light', 'tools.editor': { preset: 'vscode' } });
    expect(t.profiles.active()?.id).toBe(DEFAULT_PROFILE_ID);
    expect(t.events).toEqual([{ kind: 'created', id: 'work' }]);
  });

  it('makes ids unique and slug-safe, also for unicode and odd names', async () => {
    const t = await make();
    const a = value(await t.profiles.create({ name: 'Zoë & Co.' }));
    const b = value(await t.profiles.create({ name: '  ' + '日本語' }));
    const c = value(await t.profiles.create({ name: 'a'.repeat(100) }));
    expect(a.id).toMatch(/^[a-z0-9-]+$/);
    expect(b.id).toBe('profile');
    expect(c.id).toBe('a'.repeat(40));
    const d = value(await t.profiles.create({ name: 'ZOE   CO' }));
    expect(new Set([a.id, b.id, c.id, d.id]).size).toBe(4);
  });

  it('rejects duplicate names case-insensitively', async () => {
    const t = await make();
    value(await t.profiles.create({ name: 'Work' }));
    expect(errorCode(await t.profiles.create({ name: ' work ' }))).toBe('InvalidArgument');
    expect(errorCode(await t.profiles.create({ name: 'DEFAULT' }))).toBe('InvalidArgument');
  });

  it.each([
    ['empty name', { name: '   ' }],
    ['long name', { name: 'x'.repeat(101) }],
    ['control chars in name', { name: 'a\nb' }],
    ['bad email', { name: 'a', identity: { email: 'not-an-email' } }],
    ['email with space', { name: 'a', identity: { email: 'a b@c' } }],
    ['newline in identity name', { name: 'a', identity: { name: 'Eve\n[core] editor=evil' } }],
    ['newline in signing key', { name: 'a', identity: { signingKey: 'k\n' } }],
    ['unknown identity key', { name: 'a', identity: { token: 'ghp_x' } }],
    ['bad avatar url', { name: 'a', avatar: { kind: 'url', url: 'javascript:alert(1)' } }],
    ['avatar url with space', { name: 'a', avatar: { kind: 'url', url: 'https://x/a b' } }],
    ['unknown avatar kind', { name: 'a', avatar: { kind: 'blob' } }],
    [
      'integration with token',
      { name: 'a', integrations: [{ provider: 'github', accountId: 'x', token: 't' }] },
    ],
    ['bad provider', { name: 'a', integrations: [{ provider: 'Git Hub', accountId: 'x' }] }],
    [
      'duplicate integrations',
      {
        name: 'a',
        integrations: [
          { provider: 'github', accountId: 'x' },
          { provider: 'github', accountId: 'x' },
        ],
      },
    ],
    ['unknown preference', { name: 'a', preferences: { 'nope.key': 1 } }],
    ['non profile preference', { name: 'a', preferences: { 'commit.templates': [] } }],
    ['invalid preference value', { name: 'a', preferences: { 'ui.avatars': 'x' } }],
    ['sync without identity', { name: 'a', gitconfigSync: true }],
    ['sync without email', { name: 'a', gitconfigSync: true, identity: { name: 'N' } }],
  ])('rejects %s', async (_n, input) => {
    const t = await make();
    const r = await t.profiles.create(input as never);
    expect(errorCode(r)).toBe('InvalidArgument');
    expect(t.profiles.list()).toHaveLength(1);
  });

  it('rejects sync when no git config is available', async () => {
    const t = await make();
    const p = new ProfileService({
      store: t.store,
      clock: t.clock,
      logger: t.logger,
      tabs: t.tabs,
    });
    await p.load();
    expect(
      errorCode(
        await p.create({
          name: 'x',
          identity: { name: 'N', email: 'e@x.org' },
          gitconfigSync: true,
        }),
      ),
    ).toBe('InvalidArgument');
  });

  it('limits the number of profiles', async () => {
    const t = await make();
    for (let i = 1; i < MAX_PROFILES; i++)
      value(await t.profiles.create({ name: `P${String(i)}` }));
    expect(errorCode(await t.profiles.create({ name: 'one too many' }))).toBe('InvalidArgument');
  });

  it('accepts a url or file avatar and unicode identity', async () => {
    const t = await make();
    const p = value(
      await t.profiles.create({
        name: 'Avatars',
        avatar: { kind: 'url', url: 'https://example.org/a.png' },
        identity: { name: 'Zoë 日本', email: 'zoe@exämple.org' },
      }),
    );
    expect(p.avatar).toEqual({ kind: 'url', url: 'https://example.org/a.png' });
    value(await t.profiles.update(p.id, { avatar: { kind: 'file', path: '/home/u/me.png' } }));
  });

  it('serialises concurrent creates', async () => {
    const t = await make();
    const rs = await Promise.all([
      t.profiles.create({ name: 'A' }),
      t.profiles.create({ name: 'A' }),
      t.profiles.create({ name: 'B' }),
    ]);
    expect(rs.map((r) => r.ok)).toEqual([true, false, true]);
  });
});

describe('update', () => {
  it('changes fields, keeps the rest and bumps updatedAt', async () => {
    const t = await make();
    const p = value(await t.profiles.create(work()));
    await t.clock.advance(1000);
    const u = value(
      await t.profiles.update('work', {
        name: 'Work 2',
        identity: { name: 'Ada', email: 'a@b.org' },
      }),
    );
    expect(u.name).toBe('Work 2');
    expect(u.integrations).toEqual(p.integrations);
    expect(u.preferences).toEqual(p.preferences);
    expect(u.createdAt).toBe(p.createdAt);
    expect(u.updatedAt).toBe(p.updatedAt + 1000);
    expect(t.profiles.get('work')).toEqual(u);
  });

  it('unknown id is NotFound; invalid patches change nothing', async () => {
    const t = await make();
    expect(errorCode(await t.profiles.update('ghost', { name: 'x' }))).toBe('NotFound');
    value(await t.profiles.create({ name: 'Work' }));
    expect(errorCode(await t.profiles.update('work', { name: 'default' }))).toBe('InvalidArgument');
    expect(errorCode(await t.profiles.update('work', { preferences: { bogus: 1 } }))).toBe(
      'InvalidArgument',
    );
    expect(t.profiles.get('work')?.name).toBe('Work');
  });

  it('may keep its own name', async () => {
    const t = await make();
    value(await t.profiles.create({ name: 'Work' }));
    value(await t.profiles.update('work', { name: 'WORK' }));
  });

  it('updating the active profile applies its preferences immediately', async () => {
    const t = await make();
    await t.profiles.update(DEFAULT_PROFILE_ID, { preferences: { 'ui.theme': 'high-contrast' } });
    expect(t.settings.get('ui.theme')).toBe('high-contrast');
    await t.profiles.update(DEFAULT_PROFILE_ID, { preferences: {} });
    expect(t.settings.get('ui.theme')).toBe('dark');
  });

  it('updating an inactive profile does not touch settings or git config', async () => {
    const t = await make();
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'N', email: 'n@x.org' },
        gitconfigSync: true,
      }),
    );
    await t.profiles.update('work', {
      preferences: { 'ui.theme': 'light' },
      identity: { name: 'M', email: 'm@x.org' },
    });
    expect(t.settings.get('ui.theme')).toBe('dark');
    expect(t.git.log).toEqual([]);
  });

  it('syncs the identity for the active profile with sync and rolls back when saving fails', async () => {
    const t = await make({
      git: new FakeGitConfig({ 'user.name': 'Orig', 'user.email': 'orig@x.org' }),
    });
    await t.profiles.update(DEFAULT_PROFILE_ID, {
      identity: { name: 'Sync', email: 's@x.org' },
      gitconfigSync: true,
    });
    expect(t.git.values.get('user.name')).toBe('Sync');
    t.store.failNext('write', 'Io');
    const r = await t.profiles.update(DEFAULT_PROFILE_ID, {
      identity: { name: 'Other', email: 'o@x.org' },
    });
    expect(errorCode(r)).toBe('Io');
    expect(t.git.values.get('user.name')).toBe('Sync');
    expect(t.profiles.active()?.identity.name).toBe('Sync');
  });

  it('turning sync on requires a name and email', async () => {
    const t = await make();
    expect(errorCode(await t.profiles.update(DEFAULT_PROFILE_ID, { gitconfigSync: true }))).toBe(
      'InvalidArgument',
    );
  });
});

describe('switch', () => {
  it('saves the current tabs, restores the target tabs and applies preferences', async () => {
    const tabs = new FakeTabs([tab('/a', 0), tab('/b', 1)]);
    const t = await make({ tabs });
    value(await t.profiles.create(work()));
    const r = value(await t.profiles.switch('work'));
    expect(r.id).toBe('work');
    expect(t.profiles.active()?.id).toBe('work');
    expect(tabs.tabs).toEqual([]);
    expect(t.profiles.get(DEFAULT_PROFILE_ID)?.tabs.map((x) => x.repoPath)).toEqual(['/a', '/b']);
    expect(t.settings.get('ui.theme')).toBe('light');
    expect(t.events.at(-1)).toEqual({ kind: 'switched', id: 'work' });

    tabs.tabs = [tab('/w1', 0)];
    value(await t.profiles.switch(DEFAULT_PROFILE_ID));
    expect(tabs.tabs.map((x) => x.repoPath)).toEqual(['/a', '/b']);
    expect(t.settings.get('ui.theme')).toBe('dark');
    value(await t.profiles.switch('work'));
    expect(tabs.tabs.map((x) => x.repoPath)).toEqual(['/w1']);
  });

  it('persists tabs across a restart', async () => {
    const tabs = new FakeTabs([tab('/a')]);
    const t = await make({ tabs });
    value(await t.profiles.create({ name: 'Work' }));
    value(await t.profiles.switch('work'));
    const p2 = new ProfileService({
      store: t.store,
      clock: t.clock,
      logger: t.logger,
      tabs: new FakeTabs(),
    });
    await p2.load();
    expect(p2.active()?.id).toBe('work');
    expect(p2.get(DEFAULT_PROFILE_ID)?.tabs.map((x) => x.repoPath)).toEqual(['/a']);
  });

  it('switching to the active profile is a no-op', async () => {
    const t = await make();
    const writes = t.store.writes.length;
    value(await t.profiles.switch(DEFAULT_PROFILE_ID));
    expect(t.store.writes.length).toBe(writes);
    expect(t.tabs.setCalls).toBe(0);
  });

  it('unknown id is NotFound and changes nothing', async () => {
    const t = await make();
    expect(errorCode(await t.profiles.switch('ghost'))).toBe('NotFound');
    expect(t.tabs.setCalls).toBe(0);
  });

  it('syncs the identity of the target profile to the global git config', async () => {
    const git = new FakeGitConfig({
      'user.name': 'Orig',
      'user.email': 'orig@x.org',
      'user.signingkey': 'OLD',
    });
    const t = await make({ git });
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'Ada', email: 'ada@work.example' },
        gitconfigSync: true,
      }),
    );
    value(await t.profiles.switch('work'));
    expect(Object.fromEntries(git.values)).toEqual({
      'user.name': 'Ada',
      'user.email': 'ada@work.example',
    });
  });

  it('does not touch the git config for profiles without sync', async () => {
    const t = await make();
    value(await t.profiles.create({ name: 'Plain', identity: { name: 'P', email: 'p@x.org' } }));
    value(await t.profiles.switch('plain'));
    expect(t.git.log).toEqual([]);
  });

  it('rolls everything back when restoring the tabs fails', async () => {
    const git = new FakeGitConfig({ 'user.name': 'Orig', 'user.email': 'orig@x.org' });
    const tabs = new FakeTabs([tab('/a')]);
    const t = await make({ git, tabs });
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'Ada', email: 'ada@work.example' },
        gitconfigSync: true,
        preferences: { 'ui.theme': 'light' },
      }),
    );
    tabs.failSet = AppError.create({ code: 'Io', message: { key: 'x', fallback: 'tabs failed' } });
    const r = await t.profiles.switch('work');
    expect(errorCode(r)).toBe('Io');
    expect(t.profiles.active()?.id).toBe(DEFAULT_PROFILE_ID);
    expect(t.profiles.get(DEFAULT_PROFILE_ID)?.tabs).toEqual([]);
    expect(Object.fromEntries(git.values)).toEqual({
      'user.name': 'Orig',
      'user.email': 'orig@x.org',
    });
    expect(t.settings.get('ui.theme')).toBe('dark');
    expect(tabs.tabs.map((x) => x.repoPath)).toEqual(['/a']);
    const stored = await t.store.read('settings/profiles');
    expect(stored.ok && (stored.value?.doc as { activeId: string }).activeId).toBe(
      DEFAULT_PROFILE_ID,
    );
  });

  it('leaves everything unchanged when the git config sync fails', async () => {
    const git = new FakeGitConfig({ 'user.name': 'Orig', 'user.email': 'orig@x.org' });
    const t = await make({ git, tabs: new FakeTabs([tab('/a')]) });
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'Ada', email: 'ada@work.example' },
        gitconfigSync: true,
      }),
    );
    git.failOn = { op: 'set', key: 'user.email' };
    expect(errorCode(await t.profiles.switch('work'))).toBe('Io');
    git.failOn = undefined;
    expect(t.profiles.active()?.id).toBe(DEFAULT_PROFILE_ID);
    expect(t.tabs.setCalls).toBe(0);
    expect(git.values.get('user.name')).toBe('Orig');
    expect(git.values.get('user.email')).toBe('orig@x.org');
  });

  it('restores git config when saving the profile document fails', async () => {
    const git = new FakeGitConfig({ 'user.name': 'Orig', 'user.email': 'orig@x.org' });
    const t = await make({ git });
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'Ada', email: 'ada@work.example' },
        gitconfigSync: true,
      }),
    );
    t.store.failNext('write', 'Io');
    expect(errorCode(await t.profiles.switch('work'))).toBe('Io');
    expect(git.values.get('user.name')).toBe('Orig');
    expect(t.tabs.setCalls).toBe(0);
  });

  it('is cancellable before any change', async () => {
    const git = new FakeGitConfig();
    const t = await make({ git });
    value(
      await t.profiles.create({
        name: 'Work',
        identity: { name: 'A', email: 'a@x.org' },
        gitconfigSync: true,
      }),
    );
    const c = new AbortController();
    c.abort();
    expect(errorCode(await t.profiles.switch('work', { signal: c.signal }))).toBe('Cancelled');
    expect(git.log).toEqual([]);
    expect(t.profiles.active()?.id).toBe(DEFAULT_PROFILE_ID);
  });

  it('serialises concurrent switches: the last one wins and tabs are never lost', async () => {
    const tabs = new FakeTabs([tab('/a')]);
    const t = await make({ tabs });
    value(await t.profiles.create({ name: 'One' }));
    value(await t.profiles.create({ name: 'Two' }));
    await Promise.all([
      t.profiles.switch('one'),
      t.profiles.switch('two'),
      t.profiles.switch(DEFAULT_PROFILE_ID),
    ]);
    expect(t.profiles.active()?.id).toBe(DEFAULT_PROFILE_ID);
    expect(tabs.tabs.map((x) => x.repoPath)).toEqual(['/a']);
  });
});

describe('remove', () => {
  it('removes an inactive profile', async () => {
    const t = await make();
    value(await t.profiles.create({ name: 'Work' }));
    value(await t.profiles.remove('work'));
    expect(t.profiles.get('work')).toBeUndefined();
    expect(t.events.at(-1)).toEqual({ kind: 'removed', id: 'work' });
  });

  it('refuses the active profile and unknown ids', async () => {
    const t = await make();
    expect(errorCode(await t.profiles.remove(DEFAULT_PROFILE_ID))).toBe('InvalidArgument');
    expect(errorCode(await t.profiles.remove('ghost'))).toBe('NotFound');
    expect(t.profiles.list()).toHaveLength(1);
  });
});

describe('external changes and disposal', () => {
  it('reloads when another process changes the document and re-applies preferences', async () => {
    const t = await make();
    const doc = (await t.store.read('settings/profiles')) as {
      ok: true;
      value: { doc: { profiles: Record<string, unknown>[] } };
    };
    const profiles = doc.value.doc.profiles.map((p) => ({
      ...p,
      preferences: { 'ui.theme': 'light' },
    }));
    t.store.simulateExternalChange('settings/profiles', { ...doc.value.doc, profiles });
    await settle();
    expect(t.settings.get('ui.theme')).toBe('light');
    expect(t.events.at(-1)?.kind).toBe('reloaded');
  });

  it('stops after dispose', async () => {
    const t = await make();
    t.profiles.dispose();
    t.profiles.dispose();
    t.store.simulateExternalChange('settings/profiles', {
      schemaVersion: 1,
      activeId: 'default',
      profiles: [],
    });
    await settle();
    expect(t.events).toEqual([]);
  });

  it('a throwing listener does not break the operation', async () => {
    const t = await make();
    t.profiles.events.on('profile.changed', () => {
      throw new Error('bug');
    });
    expect((await t.profiles.create({ name: 'Zed' })).ok).toBe(true);
    expect(t.logger.find(/listener threw/)).toHaveLength(1);
  });
});

describe('ProfileBuilder', () => {
  it('builds a plain description and does not share state between builds', () => {
    const b = new ProfileBuilder('A')
      .integration('github', '1')
      .preference('ui.theme', 'light')
      .syncGitConfig(true);
    const first = b.build();
    b.integration('gitlab', '2').preference('ui.avatars', 'initials').name('B');
    const second = b.build();
    expect(first.integrations).toHaveLength(1);
    expect(first.preferences).toEqual({ 'ui.theme': 'light' });
    expect(first.gitconfigSync).toBe(true);
    expect(second.name).toBe('B');
    expect(second.integrations).toHaveLength(2);
    expect(new ProfileBuilder('X').avatar({ kind: 'initials' }).build().avatar).toEqual({
      kind: 'initials',
    });
    expect('gitconfigSync' in new ProfileBuilder('X').build()).toBe(false);
  });
});
