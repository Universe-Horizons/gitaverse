import { describe, expect, it } from 'vitest';

import { InMemoryDocumentStore } from '@git-averse/testing';

import { errorCode, settingsHarness, settle, value } from './__fixtures__/harness.js';
import {
  REPO_SETTINGS_CAP,
  settingsDocumentNames,
  type SettingsEvents,
} from './settings-service.js';

async function loaded(opts: Parameters<typeof settingsHarness>[0] = {}) {
  const h = settingsHarness(opts);
  expect((await h.settings.load()).ok).toBe(true);
  return h;
}

function track(h: {
  settings: {
    events: {
      on: (k: 'settings.changed', f: (e: SettingsEvents['settings.changed']) => void) => unknown;
    };
  };
}) {
  const seen: SettingsEvents['settings.changed'][] = [];
  h.settings.events.on('settings.changed', (e) => seen.push(e));
  return seen;
}

describe('get and set', () => {
  it('returns defaults before anything is stored', async () => {
    const { settings } = await loaded();
    expect(settings.get('ui.theme')).toBe('dark');
    expect(settings.getResolved('ui.theme')).toEqual({ value: 'dark', origin: 'default' });
    expect(settings.get('notifications.dedupeWindowMs')).toBe(5000);
    expect(settings.get('tools.diff')).toEqual({ preset: 'auto' });
  });

  it('persists a value, reports origin app and survives a restart', async () => {
    const h = await loaded();
    value(await h.settings.set('ui.theme', 'light'));
    expect(h.settings.getResolved('ui.theme')).toEqual({ value: 'light', origin: 'app' });
    const again = settingsHarness({ store: h.store });
    await again.settings.load();
    expect(again.settings.get('ui.theme')).toBe('light');
  });

  it('rejects an invalid value without writing', async () => {
    const h = await loaded();
    const r = await h.settings.setByKey('ui.avatars', 'huge');
    expect(errorCode(r)).toBe('InvalidArgument');
    expect(h.store.writes).toEqual([]);
    expect(h.settings.get('ui.avatars')).toBe('avatars');
  });

  it('rejects unknown keys, including prototype names', async () => {
    const h = await loaded();
    for (const key of ['nope', 'constructor', '__proto__', '']) {
      expect(errorCode(await h.settings.setByKey(key, 1))).toBe('InvalidArgument');
    }
    expect(h.store.writes).toEqual([]);
  });

  it('does not write when the value is unchanged', async () => {
    const h = await loaded();
    await h.settings.set('ui.theme', 'light');
    const before = h.store.writes.length;
    await h.settings.set('ui.theme', 'light');
    expect(h.store.writes.length).toBe(before);
  });

  it('validates tool selections', async () => {
    const h = await loaded();
    expect(errorCode(await h.settings.setByKey('tools.editor', { preset: 'custom' }))).toBe(
      'InvalidArgument',
    );
    value(await h.settings.set('tools.editor', { preset: 'custom', template: 'vim "{file}"' }));
    expect(h.settings.get('tools.editor').template).toBe('vim "{file}"');
  });

  it('reset removes the override', async () => {
    const h = await loaded();
    await h.settings.set('ui.theme', 'light');
    value(await h.settings.reset('ui.theme'));
    expect(h.settings.getResolved('ui.theme').origin).toBe('default');
    value(await h.settings.reset('ui.theme'));
  });

  it('emits settings.changed with the key and not for no-ops', async () => {
    const h = await loaded();
    const seen = track(h);
    await h.settings.set('ui.theme', 'light');
    await h.settings.set('ui.theme', 'light');
    await h.settings.reset('ui.theme');
    expect(seen).toEqual([
      { scope: 'app', keys: ['ui.theme'] },
      { scope: 'app', keys: ['ui.theme'] },
    ]);
  });

  it('a throwing listener does not break persistence', async () => {
    const h = await loaded();
    h.settings.events.on('settings.changed', () => {
      throw new Error('listener bug');
    });
    expect((await h.settings.set('ui.theme', 'light')).ok).toBe(true);
    expect(h.logger.find(/listener threw/)).toHaveLength(1);
    expect(h.settings.get('ui.theme')).toBe('light');
  });

  it('keeps unknown keys in the stored document (forward compatibility)', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange(settingsDocumentNames.app, {
      schemaVersion: 1,
      values: { 'future.setting': { a: 1 }, 'ui.theme': 'light' },
    });
    const h = await loaded({ store });
    expect(h.settings.get('ui.theme')).toBe('light');
    await h.settings.set('ui.avatars', 'initials');
    const stored = await store.read(settingsDocumentNames.app);
    expect(
      stored.ok &&
        (stored.value?.doc as { values: Record<string, unknown> }).values['future.setting'],
    ).toEqual({ a: 1 });
  });

  it('ignores invalid stored values and logs them once', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange(settingsDocumentNames.app, {
      schemaVersion: 1,
      values: { 'ui.avatars': 'broken', 'ui.theme': 'light' },
    });
    const h = await loaded({ store });
    expect(h.settings.get('ui.avatars')).toBe('avatars');
    expect(h.settings.get('ui.theme')).toBe('light');
    expect(h.logger.find(/invalid saved settings/)).toHaveLength(1);
  });

  it('serialises concurrent sets', async () => {
    const h = await loaded();
    await Promise.all([
      h.settings.set('ui.theme', 'light'),
      h.settings.set('ui.avatars', 'initials'),
      h.settings.set('locale.language', 'de-DE'),
    ]);
    expect(h.settings.get('ui.theme')).toBe('light');
    expect(h.settings.get('ui.avatars')).toBe('initials');
    expect(h.settings.get('locale.language')).toBe('de-DE');
  });

  it('is cancellable', async () => {
    const h = await loaded();
    const c = new AbortController();
    c.abort();
    expect(errorCode(await h.settings.set('ui.theme', 'light', { signal: c.signal }))).toBe(
      'Cancelled',
    );
    expect(h.settings.get('ui.theme')).toBe('dark');
  });

  it('propagates store write failures and leaves state untouched', async () => {
    const h = await loaded();
    h.store.failNext('write', 'Io');
    expect(errorCode(await h.settings.set('ui.theme', 'light'))).toBe('Io');
    expect(h.settings.get('ui.theme')).toBe('dark');
  });
});

describe('scopes', () => {
  it('repo overrides beat app values for repo-eligible keys', async () => {
    const h = await loaded();
    await h.settings.set('tools.editor', { preset: 'vscode' });
    await h.settings.set('tools.editor', { preset: 'sublime' }, { repo: '/work/a' });
    expect(h.settings.get('tools.editor', { repo: '/work/a' })).toEqual({ preset: 'sublime' });
    expect(h.settings.getResolved('tools.editor', { repo: '/work/a' }).origin).toBe('repo');
    expect(h.settings.get('tools.editor', { repo: '/work/b' })).toEqual({ preset: 'vscode' });
    expect(h.settings.get('tools.editor')).toEqual({ preset: 'vscode' });
  });

  it('rejects repo scope for keys that do not allow it', async () => {
    const h = await loaded();
    expect(errorCode(await h.settings.set('ui.theme', 'light', { repo: '/r' }))).toBe(
      'InvalidArgument',
    );
    expect(errorCode(await h.settings.set('tools.diff', { preset: 'auto' }, { repo: '  ' }))).toBe(
      'InvalidArgument',
    );
  });

  it('repo keys are compared like paths (trailing separator, Windows case)', async () => {
    const h = await loaded();
    await h.settings.set('commit.defaultTemplateId', 'x', { repo: '/work/a/' });
    expect(h.settings.get('commit.defaultTemplateId', { repo: '/work/a' })).toBe('x');
    await h.settings.set('commit.defaultTemplateId', 'w', { repo: 'C:\\Work\\Repo' });
    expect(h.settings.get('commit.defaultTemplateId', { repo: 'c:/work/repo/' })).toBe('w');
  });

  it('resetting the last override removes the repo entry', async () => {
    const h = await loaded();
    await h.settings.set('commit.defaultTemplateId', 'x', { repo: '/r' });
    await h.settings.reset('commit.defaultTemplateId', { repo: '/r' });
    const stored = await h.store.read(settingsDocumentNames.repos);
    expect(stored.ok && (stored.value?.doc as { repos: unknown[] }).repos).toEqual([]);
    expect(h.settings.getResolved('commit.defaultTemplateId', { repo: '/r' }).origin).toBe(
      'default',
    );
  });

  it('caps the number of repositories with overrides, dropping the oldest', async () => {
    const h = await loaded();
    for (let i = 0; i < REPO_SETTINGS_CAP + 3; i++) {
      await h.settings.set('commit.defaultTemplateId', 'x', { repo: `/r/${String(i)}` });
    }
    expect(h.settings.get('commit.defaultTemplateId', { repo: '/r/0' })).toBeNull();
    expect(
      h.settings.get('commit.defaultTemplateId', { repo: `/r/${String(REPO_SETTINGS_CAP + 2)}` }),
    ).toBe('x');
  });

  it('emits repo scope events with the repo', async () => {
    const h = await loaded();
    const seen = track(h);
    await h.settings.set('commit.defaultTemplateId', 'x', { repo: '/r' });
    expect(seen).toEqual([{ scope: 'repo', keys: ['commit.defaultTemplateId'], repo: '/r' }]);
  });

  it('profile layer sits between app and repo and only for profile keys', async () => {
    const h = await loaded();
    const seen = track(h);
    await h.settings.set('ui.theme', 'light');
    h.settings.setProfileLayer({ 'ui.theme': 'high-contrast', 'tools.editor': { preset: 'zed' } });
    expect(h.settings.getResolved('ui.theme')).toEqual({
      value: 'high-contrast',
      origin: 'profile',
    });
    await h.settings.set('tools.editor', { preset: 'sublime' }, { repo: '/r' });
    expect(h.settings.get('tools.editor', { repo: '/r' })).toEqual({ preset: 'sublime' });
    expect(h.settings.get('tools.editor')).toEqual({ preset: 'zed' });
    expect(seen.filter((e) => e.scope === 'profile')).toEqual([
      { scope: 'profile', keys: ['tools.editor', 'ui.theme'] },
    ]);
  });

  it('profile layer drops invalid and out-of-scope entries', async () => {
    const h = await loaded();
    h.settings.setProfileLayer({
      'commit.templates': [],
      'ui.avatars': 'nope',
      'ui.theme': 'light',
    });
    expect(h.settings.get('ui.theme')).toBe('light');
    expect(h.settings.get('ui.avatars')).toBe('avatars');
    expect(h.settings.get('commit.templates')).toEqual([]);
    expect(h.logger.find(/profile preferences/)).toHaveLength(1);
  });

  it('clearing the profile layer restores the app value and emits', async () => {
    const h = await loaded();
    await h.settings.set('ui.theme', 'light');
    h.settings.setProfileLayer({ 'ui.theme': 'dark' });
    const seen = track(h);
    h.settings.setProfileLayer({});
    expect(h.settings.get('ui.theme')).toBe('light');
    expect(seen).toEqual([{ scope: 'profile', keys: ['ui.theme'] }]);
    h.settings.setProfileLayer({});
    expect(seen).toHaveLength(1);
  });
});

describe('validate', () => {
  it('accepts a valid document and parses values', async () => {
    const { settings } = await loaded();
    const r = settings.validate({
      schemaVersion: 1,
      values: { 'tools.diff': {}, 'ui.theme': 'light' },
    });
    expect(r).toEqual({
      ok: true,
      value: {
        schemaVersion: 1,
        values: { 'tools.diff': { preset: 'auto' }, 'ui.theme': 'light' },
      },
    });
  });

  it('reports unknown keys and bad values', async () => {
    const { settings } = await loaded();
    const r = settings.validate({ schemaVersion: 1, values: { nope: 1, 'ui.avatars': 3 } });
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(!r.ok && (r.error.details['issues'] as unknown[]).length).toBe(2);
  });

  it.each([
    null,
    'x',
    [],
    { values: {} },
    { schemaVersion: 0, values: {} },
    { schemaVersion: 1 },
    { schemaVersion: 1, values: {}, extra: 1 },
  ])('rejects malformed document %j', async (doc) => {
    const { settings } = await loaded();
    expect(errorCode(settings.validate(doc))).toBe('InvalidArgument');
  });

  it('reports a newer schema version as Unsupported', async () => {
    const { settings } = await loaded();
    expect(errorCode(settings.validate({ schemaVersion: 2, values: {} }))).toBe('Unsupported');
  });

  it('does not apply anything', async () => {
    const h = await loaded();
    h.settings.validate({ schemaVersion: 1, values: { 'ui.theme': 'light' } });
    expect(h.settings.get('ui.theme')).toBe('dark');
    expect(h.store.writes).toEqual([]);
  });
});

describe('load and external changes', () => {
  it('survives a corrupt app document: defaults, ParseError, backup, still writable', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange(settingsDocumentNames.app, { schemaVersion: 1, values: 'oops' });
    const h = settingsHarness({ store });
    const r = await h.settings.load();
    expect(errorCode(r)).toBe('ParseError');
    expect(h.settings.get('ui.theme')).toBe('dark');
    expect((await h.settings.set('ui.theme', 'light')).ok).toBe(true);
    expect(h.settings.get('ui.theme')).toBe('light');
  });

  it('other documents still load when one is unusable', async () => {
    const store = new InMemoryDocumentStore();
    store.simulateExternalChange(settingsDocumentNames.app, { schemaVersion: 9, values: {} });
    store.simulateExternalChange(settingsDocumentNames.keybindings, {
      schemaVersion: 1,
      bindings: [{ key: 'ctrl+k', command: 'x' }],
    });
    const h = settingsHarness({ store });
    expect(errorCode(await h.settings.load())).toBe('Unsupported');
    expect(h.settings.keybindings.user()).toHaveLength(1);
    expect(errorCode(await h.settings.set('ui.theme', 'light'))).toBe('Unsupported');
  });

  it('load is cancellable and reports Io', async () => {
    const h = settingsHarness();
    const c = new AbortController();
    c.abort();
    expect(errorCode(await h.settings.load({ signal: c.signal }))).toBe('Cancelled');
    h.store.failNext('read', 'Io');
    expect(errorCode(await h.settings.load())).toBe('Io');
  });

  it('live reloads app settings changed by another process', async () => {
    const h = await loaded();
    const seen = track(h);
    h.store.simulateExternalChange(settingsDocumentNames.app, {
      schemaVersion: 1,
      values: { 'ui.theme': 'high-contrast' },
    });
    await settle();
    expect(h.settings.get('ui.theme')).toBe('high-contrast');
    expect(seen).toContainEqual({ scope: 'app', keys: [] });
  });

  it('live reloads repo overrides', async () => {
    const h = await loaded();
    h.store.simulateExternalChange(settingsDocumentNames.repos, {
      schemaVersion: 1,
      repos: [{ key: '/r', values: { 'commit.defaultTemplateId': 'abc' } }],
    });
    await settle();
    expect(h.settings.get('commit.defaultTemplateId', { repo: '/r' })).toBe('abc');
  });

  it('does not emit for its own writes via the watcher', async () => {
    const h = await loaded();
    const seen = track(h);
    await h.settings.set('ui.theme', 'light');
    await settle();
    expect(seen).toEqual([{ scope: 'app', keys: ['ui.theme'] }]);
  });

  it('dispose stops reloading and is idempotent', async () => {
    const h = await loaded();
    h.settings.dispose();
    h.settings.dispose();
    h.store.simulateExternalChange(settingsDocumentNames.app, {
      schemaVersion: 1,
      values: { 'ui.theme': 'light' },
    });
    await settle();
    expect(h.settings.get('ui.theme')).toBe('dark');
  });

  it('logs a failed reload', async () => {
    const h = await loaded();
    h.store.failNext('read', 'Io');
    h.store.simulateExternalChange(settingsDocumentNames.app, { schemaVersion: 1, values: {} });
    await settle();
    expect(h.logger.find(/reload failed/)).toHaveLength(1);
  });
});

describe('keybindings', () => {
  it('start with the defaults', async () => {
    const { settings } = await loaded();
    const r = settings.keybindings.resolve();
    expect(r.bindings.length).toBeGreaterThan(30);
    expect(r.conflicts).toEqual([]);
  });

  it('setUser persists, resolves per platform and emits', async () => {
    const h = await loaded({ platform: 'darwin' });
    const seen = track(h);
    value(await h.settings.keybindings.setUser([{ key: 'mod+k', command: 'my.cmd' }]));
    expect(
      h.settings.keybindings.resolve().bindings.find((b) => b.command === 'my.cmd')?.chord,
    ).toBe('meta+k');
    expect(seen).toEqual([{ scope: 'keybindings', keys: [] }]);
  });

  it('setUser rejects invalid entries and keeps the old list', async () => {
    const h = await loaded();
    await h.settings.keybindings.setUser([{ key: 'ctrl+k', command: 'a' }]);
    expect(
      errorCode(
        await h.settings.keybindings.setUser([
          { key: 'ctrl+k', command: 'a' },
          { key: 'ctrl+', command: 'b' },
        ]),
      ),
    ).toBe('InvalidArgument');
    expect(h.settings.keybindings.user()).toEqual([{ key: 'ctrl+k', command: 'a' }]);
  });

  it('importJsonc accepts comments and returns the resolution with conflicts', async () => {
    const h = await loaded();
    const r = await h.settings.keybindings.importJsonc(`// mine
[
  { "key": "ctrl+k", "command": "a" }, // first
  { "key": "ctrl+k", "command": "b" },
]`);
    expect(r.ok && r.value.conflicts).toEqual([
      { chord: 'ctrl+k', kind: 'duplicate', commands: ['a', 'b'] },
    ]);
  });

  it('importJsonc rejects non-arrays and syntax errors', async () => {
    const h = await loaded();
    expect(errorCode(await h.settings.keybindings.importJsonc('{"key":"x"}'))).toBe(
      'InvalidArgument',
    );
    expect(errorCode(await h.settings.keybindings.importJsonc('[{'))).toBe('ParseError');
  });

  it('exportJsonc round-trips through importJsonc', async () => {
    const h = await loaded();
    const list = [
      { key: 'ctrl+k ctrl+c', command: 'x', when: 'a && b' },
      { key: 'ctrl+s', command: '-stage.all' },
    ];
    await h.settings.keybindings.setUser(list);
    const text = h.settings.keybindings.exportJsonc();
    expect(text.startsWith('//')).toBe(true);
    const other = await loaded();
    await other.settings.keybindings.importJsonc(text);
    expect(other.settings.keybindings.user()).toEqual(list);
  });

  it('live reloads a hand edited keybindings document and tolerates invalid entries', async () => {
    const h = await loaded();
    const seen = track(h);
    h.store.simulateExternalChange(settingsDocumentNames.keybindings, {
      schemaVersion: 1,
      bindings: [{ key: 'ctrl+9', command: 'live' }, 'junk', { key: 'zzz', command: 'bad' }],
    });
    await settle();
    const r = h.settings.keybindings.resolve();
    expect(r.bindings.some((b) => b.command === 'live')).toBe(true);
    expect(r.issues.map((i) => i.index)).toEqual([1, 2]);
    expect(seen).toContainEqual({ scope: 'keybindings', keys: [] });
  });

  it('flags user commands the host does not know', async () => {
    const h = await loaded({ knownCommands: () => ['known.cmd'] });
    await h.settings.keybindings.setUser([
      { key: 'ctrl+1', command: 'known.cmd' },
      { key: 'ctrl+2', command: 'mystery.cmd' },
    ]);
    expect(h.settings.keybindings.unknownCommands()).toEqual(['mystery.cmd']);
    const none = await loaded();
    expect(none.settings.keybindings.unknownCommands()).toEqual([]);
  });

  it('removing a default via "-command" works end to end', async () => {
    const h = await loaded();
    await h.settings.keybindings.setUser([{ key: 'mod+p', command: '-palette.open' }]);
    expect(
      h.settings.keybindings.resolve().bindings.some((b) => b.command === 'palette.open'),
    ).toBe(false);
  });
});

describe('themes', () => {
  const themeFile = (o: Record<string, unknown> = {}) =>
    JSON.stringify({
      id: 'solar',
      name: 'Solar',
      base: 'light',
      colors: { '--ga-bg': '#fdf6e3' },
      ...o,
    });

  it('lists built-ins first, then custom themes', async () => {
    const h = await loaded();
    await h.settings.themes.importFile(themeFile());
    expect(h.settings.themes.list().map((t) => t.id)).toEqual([
      'light',
      'dark',
      'high-contrast',
      'solar',
    ]);
  });

  it('imports, replaces by id and removes', async () => {
    const h = await loaded();
    const seen = track(h);
    value(await h.settings.themes.importFile(themeFile()));
    value(await h.settings.themes.importFile(themeFile({ name: 'Solar 2' })));
    expect(h.settings.themes.custom()).toHaveLength(1);
    expect(h.settings.themes.resolve('solar').name).toBe('Solar 2');
    value(await h.settings.themes.remove('solar'));
    expect(h.settings.themes.custom()).toHaveLength(0);
    expect(seen.every((e) => e.scope === 'themes')).toBe(true);
    expect(seen).toHaveLength(3);
  });

  it('rejects invalid theme files and reserved ids', async () => {
    const h = await loaded();
    expect(errorCode(await h.settings.themes.importFile(themeFile({ id: 'dark' })))).toBe(
      'InvalidArgument',
    );
    expect(
      errorCode(await h.settings.themes.importFile(themeFile({ colors: { '--x': 'url(x)' } }))),
    ).toBe('InvalidArgument');
    expect(errorCode(await h.settings.themes.importFile('{'))).toBe('ParseError');
    expect(errorCode(await h.settings.themes.remove('dark'))).toBe('InvalidArgument');
    expect(h.store.writes).toEqual([]);
  });

  it('removing an unknown theme is a no-op', async () => {
    const h = await loaded();
    value(await h.settings.themes.remove('ghost'));
    expect(h.store.writes).toEqual([]);
  });

  it('active honours sync with the OS scheme and falls back for a removed theme', async () => {
    const h = await loaded();
    await h.settings.themes.importFile(themeFile());
    await h.settings.set('ui.themeSync', true);
    await h.settings.set('ui.themeDark', 'solar');
    expect(h.settings.themes.active('dark').id).toBe('solar');
    expect(h.settings.themes.active('light').id).toBe('light');
    await h.settings.themes.remove('solar');
    expect(h.settings.themes.active('dark').id).toBe('dark');
    await h.settings.set('ui.themeSync', false);
    await h.settings.set('ui.theme', 'high-contrast');
    expect(h.settings.themes.active('dark').id).toBe('high-contrast');
  });

  it('limits the number of custom themes', async () => {
    const h = await loaded();
    for (let i = 0; i < 200; i++)
      value(await h.settings.themes.importFile(themeFile({ id: `t${String(i)}` })));
    expect(errorCode(await h.settings.themes.importFile(themeFile({ id: 'one-too-many' })))).toBe(
      'InvalidArgument',
    );
    value(await h.settings.themes.importFile(themeFile({ id: 't5', name: 'Replaced' })));
  }, 20_000);

  it('live reload picks up an edited theme and skips invalid or duplicate stored themes', async () => {
    const h = await loaded();
    const good = { id: 'one', name: 'One', base: 'dark', colors: {} };
    h.store.simulateExternalChange(settingsDocumentNames.themes, {
      schemaVersion: 1,
      themes: [
        good,
        good,
        { id: 'dark', name: 'x', base: 'dark', colors: {} },
        { id: 'bad', name: '', base: 'dark', colors: {} },
        5,
      ],
    });
    await settle();
    expect(h.settings.themes.custom().map((t) => t.id)).toEqual(['one']);
    expect(h.logger.find(/invalid saved theme/).length).toBe(4);
  });
});
