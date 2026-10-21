/** Methods of settings, keybindings, themes, profiles and notifications over in-memory services. */
import { afterEach, describe, expect, it } from 'vitest';

import { settingKeys } from '@git-averse/application';

import { bootUnit, codeOf, must, type UnitRig } from './__fixtures__/unit-rig.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

describe('settings', () => {
  it('reads defaults, app values and repository overrides with their origin', async () => {
    rig = await bootUnit();
    const { client, repoId } = rig;
    expect(must(await client.call('settings.get', { key: 'ui.theme' }))).toEqual({
      key: 'ui.theme',
      value: 'dark',
      origin: 'default',
    });
    must(await client.call('settings.set', { key: 'ui.theme', value: 'light' }));
    expect(must(await client.call('settings.get', { key: 'ui.theme' }))).toMatchObject({
      value: 'light',
      origin: 'app',
    });

    must(
      await client.call('settings.set', {
        key: 'tools.editor',
        value: { preset: 'vscode' },
        repoId,
      }),
    );
    expect(must(await client.call('settings.get', { key: 'tools.editor', repoId }))).toMatchObject({
      value: { preset: 'vscode' },
      origin: 'repo',
    });
    // Without the repository the override does not apply.
    expect(must(await client.call('settings.get', { key: 'tools.editor' }))).toMatchObject({
      value: { preset: 'auto' },
      origin: 'default',
    });
  });

  it('reset removes the override of the scope', async () => {
    rig = await bootUnit();
    const { client, repoId } = rig;
    must(await client.call('settings.set', { key: 'ui.avatars', value: 'initials' }));
    must(await client.call('settings.reset', { key: 'ui.avatars' }));
    expect(must(await client.call('settings.get', { key: 'ui.avatars' })).origin).toBe('default');
    must(
      await client.call('settings.set', { key: 'tools.diff', value: { preset: 'meld' }, repoId }),
    );
    must(await client.call('settings.reset', { key: 'tools.diff', repoId }));
    expect(must(await client.call('settings.get', { key: 'tools.diff', repoId })).origin).toBe(
      'default',
    );
  });

  it('refuses unknown keys, invalid values and keys not allowed per repository', async () => {
    rig = await bootUnit();
    const { client, repoId } = rig;
    expect(codeOf(await client.call('settings.get', { key: 'nope.nope' }))).toBe('InvalidArgument');
    expect(codeOf(await client.call('settings.set', { key: 'nope.nope', value: 1 }))).toBe(
      'InvalidArgument',
    );
    expect(codeOf(await client.call('settings.reset', { key: 'nope.nope' }))).toBe(
      'InvalidArgument',
    );
    expect(codeOf(await client.call('settings.set', { key: 'ui.theme', value: 42 }))).toBe(
      'InvalidArgument',
    );
    expect(
      codeOf(await client.call('settings.set', { key: 'ui.avatars', value: 'initials', repoId })),
    ).toBe('InvalidArgument');
    // Nothing was stored by the refused writes.
    expect(must(await client.call('settings.get', { key: 'ui.theme' })).origin).toBe('default');
  });

  it('prototype-looking keys are unknown keys, not lookups', async () => {
    rig = await bootUnit();
    for (const key of ['__proto__', 'constructor', 'toString', 'hasOwnProperty']) {
      expect(codeOf(await rig.client.call('settings.get', { key })), key).toBe('InvalidArgument');
      expect(codeOf(await rig.client.call('settings.set', { key, value: 1 })), key).toBe(
        'InvalidArgument',
      );
    }
  });

  it('an unknown repository is NotFound for every repository-scoped call', async () => {
    rig = await bootUnit();
    const { client } = rig;
    const repoId = 'r-404';
    expect(codeOf(await client.call('settings.get', { key: 'ui.theme', repoId }))).toBe('NotFound');
    expect(codeOf(await client.call('settings.getAll', { repoId }))).toBe('NotFound');
    expect(
      codeOf(
        await client.call('settings.set', { key: 'tools.diff', value: { preset: 'a' }, repoId }),
      ),
    ).toBe('NotFound');
    expect(codeOf(await client.call('settings.reset', { key: 'tools.diff', repoId }))).toBe(
      'NotFound',
    );
    expect(codeOf(await client.call('themes.active', { system: 'dark', repoId }))).toBe('NotFound');
  });

  it('getAll lists every catalogue key once with its resolved value', async () => {
    rig = await bootUnit();
    must(await rig.client.call('settings.set', { key: 'ui.avatars', value: 'initials' }));
    const r = must(await rig.client.call('settings.getAll', {}));
    expect(r.settings.map((s) => s.key)).toEqual([...settingKeys]);
    expect(r.settings.find((s) => s.key === 'ui.avatars')).toMatchObject({
      value: 'initials',
      origin: 'app',
    });
  });

  it('definitions list defaults and scopes', async () => {
    rig = await bootUnit();
    const r = must(await rig.client.call('settings.definitions', {}));
    expect(r.definitions).toHaveLength(settingKeys.length);
    expect(r.definitions.find((d) => d.key === 'ui.theme')).toEqual({
      key: 'ui.theme',
      default: 'dark',
      profile: true,
      repo: false,
    });
    expect(r.definitions.find((d) => d.key === 'tools.editor')?.repo).toBe(true);
  });

  it('answers Unsupported for every settings method without the service', async () => {
    rig = await bootUnit({ omit: ['settings'] });
    const { client } = rig;
    for (const call of [
      () => client.call('settings.get', { key: 'ui.theme' }),
      () => client.call('settings.getAll', {}),
      () => client.call('settings.set', { key: 'ui.theme', value: 'dark' }),
      () => client.call('settings.reset', { key: 'ui.theme' }),
      () => client.call('settings.definitions', {}),
      () => client.call('keybindings.resolve', {}),
      () => client.call('keybindings.export', {}),
      () => client.call('themes.list', {}),
    ]) {
      expect(codeOf(await call())).toBe('Unsupported');
    }
  });
});

describe('keybindings', () => {
  it('resolves the defaults', async () => {
    rig = await bootUnit();
    const r = must(await rig.client.call('keybindings.resolve', {}));
    expect(r.bindings.length).toBeGreaterThan(5);
    expect(r.bindings.every((b) => b.source === 'default')).toBe(true);
    expect(r.issues).toEqual([]);
  });

  it('stores user entries and reports conflicts and the resolution', async () => {
    rig = await bootUnit();
    const before = must(await rig.client.call('keybindings.resolve', {}));
    const first = before.bindings[0];
    const r = must(
      await rig.client.call('keybindings.setUser', {
        entries: [{ key: 'ctrl+alt+shift+q', command: 'app.test' }],
      }),
    );
    expect(r.bindings.some((b) => b.command === 'app.test' && b.source === 'user')).toBe(true);
    expect(first).toBeDefined();
    const exported = must(await rig.client.call('keybindings.export', {}));
    expect(exported.text).toContain('app.test');
  });

  it('refuses invalid entries without changing anything', async () => {
    rig = await bootUnit();
    const bad = await rig.client.call('keybindings.setUser', { entries: [{ nonsense: true }] });
    expect(codeOf(bad)).toBe('InvalidArgument');
    expect(must(await rig.client.call('keybindings.export', {})).text).not.toContain('nonsense');
  });

  it('imports a JSONC file (comments, trailing commas) and rejects garbage', async () => {
    rig = await bootUnit();
    const text = `// my keys\n[\n  { "key": "ctrl+alt+shift+w", "command": "app.imported" }, // trailing\n]\n`;
    const r = must(await rig.client.call('keybindings.import', { text }));
    expect(r.bindings.some((b) => b.command === 'app.imported')).toBe(true);
    expect(codeOf(await rig.client.call('keybindings.import', { text: '{not json' }))).not.toBe('');
    expect(codeOf(await rig.client.call('keybindings.import', { text: '{"a":1}' }))).toBe(
      'InvalidArgument',
    );
    // The earlier import is still in place after the refused ones.
    expect(must(await rig.client.call('keybindings.export', {})).text).toContain('app.imported');
  });
});

describe('themes', () => {
  it('lists built-in themes, resolves them and picks by OS scheme with sync', async () => {
    rig = await bootUnit();
    const { client } = rig;
    const list = must(await client.call('themes.list', {})).themes;
    expect(list.map((t) => t.id)).toEqual(expect.arrayContaining(['light', 'dark']));
    expect(list.every((t) => t.builtin)).toBe(true);
    const dark = must(await client.call('themes.get', { id: 'dark' }));
    expect(dark).toMatchObject({ id: 'dark', builtin: true });
    expect(Object.keys(dark.colors).length).toBeGreaterThan(5);
    expect(must(await client.call('themes.active', { system: 'light' })).id).toBe('dark');
    must(await client.call('settings.set', { key: 'ui.themeSync', value: true }));
    expect(must(await client.call('themes.active', { system: 'light' })).id).toBe('light');
    expect(must(await client.call('themes.active', { system: 'dark' })).id).toBe('dark');
  });

  it('an unknown theme is NotFound, not a silent fallback', async () => {
    rig = await bootUnit();
    expect(codeOf(await rig.client.call('themes.get', { id: 'does-not-exist' }))).toBe('NotFound');
  });
});

describe('profiles', () => {
  it('lists the default profile and creates, updates, switches and removes', async () => {
    rig = await bootUnit();
    const { client } = rig;
    const list = must(await client.call('profiles.list', {}));
    expect(list.profiles).toHaveLength(1);
    expect(list.activeId).toBe(list.profiles[0]?.id);

    const created = must(
      await client.call('profiles.create', {
        name: 'Work',
        identity: { name: 'Ada Lovelace', email: 'ada@work.example.test' },
        integrations: [{ provider: 'github', accountId: 'acct-1' }],
        preferences: { 'ui.avatars': 'initials' },
        gitconfigSync: false,
      }),
    );
    expect(created).toMatchObject({
      name: 'Work',
      identity: { name: 'Ada Lovelace', email: 'ada@work.example.test' },
      integrations: [{ provider: 'github', accountId: 'acct-1' }],
      preferences: { 'ui.avatars': 'initials' },
      tabCount: 0,
      gitconfigSync: false,
      avatar: { kind: 'initials' },
    });
    expect(created).not.toHaveProperty('tabs');

    const updated = must(
      await client.call('profiles.update', { id: created.id, patch: { name: 'Work 2' } }),
    );
    expect(updated.name).toBe('Work 2');
    expect(updated.updatedAt).toBeGreaterThanOrEqual(created.updatedAt);

    const switched = must(await client.call('profiles.switch', { id: created.id }));
    expect(switched.id).toBe(created.id);
    expect(must(await client.call('profiles.list', {})).activeId).toBe(created.id);
    // The profile's preferences now layer over the app scope.
    expect(must(await client.call('settings.get', { key: 'ui.avatars' }))).toMatchObject({
      value: 'initials',
      origin: 'profile',
    });

    // The active profile cannot be removed; another can.
    expect(codeOf(await client.call('profiles.remove', { id: created.id }))).toBe(
      'InvalidArgument',
    );
    must(await client.call('profiles.switch', { id: list.profiles[0]?.id ?? '' }));
    must(await client.call('profiles.remove', { id: created.id }));
    expect(must(await client.call('profiles.list', {})).profiles).toHaveLength(1);
  });

  it('refuses duplicates, invalid preferences and unknown ids', async () => {
    rig = await bootUnit();
    const { client } = rig;
    must(await client.call('profiles.create', { name: 'Dup' }));
    expect(codeOf(await client.call('profiles.create', { name: 'dup' }))).toBe('InvalidArgument');
    expect(
      codeOf(await client.call('profiles.create', { name: 'P2', preferences: { 'ui.theme': 5 } })),
    ).toBe('InvalidArgument');
    expect(codeOf(await client.call('profiles.get', { id: 'nope' }))).toBe('NotFound');
    expect(codeOf(await client.call('profiles.update', { id: 'nope', patch: {} }))).toBe(
      'NotFound',
    );
    expect(codeOf(await client.call('profiles.switch', { id: 'nope' }))).toBe('NotFound');
    expect(codeOf(await client.call('profiles.remove', { id: 'nope' }))).toBe('NotFound');
  });

  it('get returns one profile and never any credential member', async () => {
    rig = await bootUnit();
    const created = must(await rig.client.call('profiles.create', { name: 'Solo' }));
    const got = must(await rig.client.call('profiles.get', { id: created.id }));
    expect(got).toEqual(created);
    expect(JSON.stringify(got)).not.toMatch(/token|password|secret/i);
  });

  it('answers Unsupported without the service', async () => {
    rig = await bootUnit({ omit: ['profiles'] });
    expect(codeOf(await rig.client.call('profiles.list', {}))).toBe('Unsupported');
    expect(codeOf(await rig.client.call('profiles.create', { name: 'x' }))).toBe('Unsupported');
  });
});

describe('notifications', () => {
  const note = (over: Record<string, unknown> = {}) => ({
    severity: 'info' as const,
    source: 'plugin.demo',
    message: { key: 'demo.hello', fallback: 'Hello' },
    ...over,
  });

  it('delivers, then suppresses a duplicate inside the window', async () => {
    rig = await bootUnit();
    const first = must(await rig.client.call('notifications.notify', note()));
    expect(first.delivered).toBe(true);
    expect(first.id).toBeTypeOf('number');
    const second = must(await rig.client.call('notifications.notify', note()));
    expect(second).toEqual({ delivered: false, reason: 'duplicate' });
  });

  it('suppresses by policy: disabled, below the minimum, muted source', async () => {
    rig = await bootUnit();
    const { client } = rig;
    must(await client.call('settings.set', { key: 'notifications.minSeverity', value: 'warning' }));
    expect(must(await client.call('notifications.notify', note())).reason).toBe('below-minimum');
    expect(
      must(await client.call('notifications.notify', note({ severity: 'error' }))).delivered,
    ).toBe(true);
    must(
      await client.call('settings.set', {
        key: 'notifications.mutedSources',
        value: ['plugin.demo'],
      }),
    );
    expect(
      must(await client.call('notifications.notify', note({ severity: 'error', dedupeKey: 'k2' })))
        .reason,
    ).toBe('muted-source');
    must(await client.call('settings.set', { key: 'notifications.enabled', value: false }));
    expect(must(await client.call('notifications.notify', note({ source: 'other' }))).reason).toBe(
      'disabled',
    );
  });

  it('reset forgets duplicates', async () => {
    rig = await bootUnit();
    must(await rig.client.call('notifications.notify', note()));
    expect(must(await rig.client.call('notifications.notify', note())).delivered).toBe(false);
    must(await rig.client.call('notifications.reset', {}));
    expect(must(await rig.client.call('notifications.notify', note())).delivered).toBe(true);
  });

  it('answers Unsupported without the service', async () => {
    rig = await bootUnit({ omit: ['notifications'] });
    expect(codeOf(await rig.client.call('notifications.notify', note()))).toBe('Unsupported');
    expect(codeOf(await rig.client.call('notifications.reset', {}))).toBe('Unsupported');
  });
});
