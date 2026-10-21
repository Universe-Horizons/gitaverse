import { describe, expect, it } from 'vitest';

import {
  SETTINGS_SCHEMA_VERSION,
  commitTemplateSchema,
  isSettingKey,
  settingDefinitions,
  settingKeys,
  toolKinds,
  toolSelectionSchema,
  validateValues,
  validateValuesStrict,
} from './settings-model.js';

describe('catalogue', () => {
  it('every default satisfies its own schema', () => {
    for (const key of settingKeys) {
      const d = settingDefinitions[key];
      const r = d.schema.safeParse(d.defaultValue);
      expect(r.success, key).toBe(true);
      if (r.success) expect(r.data, key).toEqual(d.defaultValue);
    }
  });

  it('keys are dotted and unique, and cover the F-136..F-146 areas', () => {
    expect(new Set(settingKeys).size).toBe(settingKeys.length);
    for (const k of settingKeys) expect(k).toMatch(/^[a-z]+\.[A-Za-z]+$/);
    for (const prefix of ['ui.', 'locale.', 'tools.', 'commit.', 'notifications.']) {
      expect(settingKeys.some((k) => k.startsWith(prefix))).toBe(true);
    }
    for (const kind of toolKinds) expect(isSettingKey(`tools.${kind}`)).toBe(true);
  });

  it('isSettingKey rejects prototype names and unknowns', () => {
    for (const k of ['constructor', '__proto__', 'toString', 'ui', 'ui.nope', '']) {
      expect(isSettingKey(k)).toBe(false);
    }
  });

  it('commit settings are repo scoped, tools are profile and repo scoped, ui is profile scoped', () => {
    expect(settingDefinitions['commit.templates'].repo).toBe(true);
    expect(settingDefinitions['commit.templates'].profile).toBe(false);
    expect(settingDefinitions['tools.diff']).toMatchObject({ repo: true, profile: true });
    expect(settingDefinitions['ui.theme']).toMatchObject({ repo: false, profile: true });
  });

  it('default notification routes put errors on both channels', () => {
    expect(settingDefinitions['notifications.routes'].defaultValue).toEqual({
      info: 'toast',
      success: 'toast',
      warning: 'toast',
      error: 'both',
    });
  });
});

describe('toolSelectionSchema', () => {
  it('defaults the preset to auto', () => {
    expect(toolSelectionSchema.parse({})).toEqual({ preset: 'auto' });
  });
  it('requires a template for custom and forbids it otherwise', () => {
    expect(toolSelectionSchema.safeParse({ preset: 'custom' }).success).toBe(false);
    expect(toolSelectionSchema.safeParse({ preset: 'vscode', template: 'x' }).success).toBe(false);
    expect(
      toolSelectionSchema.safeParse({
        preset: 'custom',
        template: 'alacritty --working-directory "{repo}"',
      }).success,
    ).toBe(true);
  });
  it('validates the custom template', () => {
    for (const template of ['"unterminated', '{repo} x', 't {bogus}', '']) {
      expect(toolSelectionSchema.safeParse({ preset: 'custom', template }).success).toBe(false);
    }
  });
  it('rejects bad preset ids and unknown keys', () => {
    for (const preset of ['Has Space', '../x', '', 'a'.repeat(50)]) {
      expect(toolSelectionSchema.safeParse({ preset }).success).toBe(false);
    }
    expect(toolSelectionSchema.safeParse({ preset: 'auto', extra: 1 }).success).toBe(false);
  });
});

describe('specific schemas', () => {
  it('locale.language accepts system and canonical tags only', () => {
    const s = settingDefinitions['locale.language'].schema;
    for (const ok of ['system', 'en', 'en-US', 'de-DE', 'zh-Hant-TW', 'pt-BR'])
      expect(s.safeParse(ok).success, ok).toBe(true);
    for (const bad of ['', 'en_US', 'x'.repeat(40), 'e', '!!'])
      expect(s.safeParse(bad).success, bad).toBe(false);
  });

  it('notifications.dedupeWindowMs is a bounded integer', () => {
    const s = settingDefinitions['notifications.dedupeWindowMs'].schema;
    expect(s.safeParse(0).success).toBe(true);
    expect(s.safeParse(3_600_000).success).toBe(true);
    for (const bad of [-1, 1.5, 3_600_001, '5', Number.NaN])
      expect(s.safeParse(bad).success).toBe(false);
  });

  it('ui.hiddenPanels is limited in size and shape', () => {
    const s = settingDefinitions['ui.hiddenPanels'].schema;
    expect(s.safeParse(['left', 'details.diff']).success).toBe(true);
    expect(s.safeParse(Array.from({ length: 51 }, (_, i) => `p${String(i)}`)).success).toBe(false);
    expect(s.safeParse(['Bad Panel']).success).toBe(false);
  });

  it('commit templates have a slug id and bounded body', () => {
    expect(commitTemplateSchema.safeParse({ id: 'fix', name: 'Fix', body: 'x' }).success).toBe(
      true,
    );
    expect(commitTemplateSchema.safeParse({ id: 'Fix', name: 'Fix', body: 'x' }).success).toBe(
      false,
    );
    expect(
      commitTemplateSchema.safeParse({ id: 'fix', name: 'Fix', body: 'x'.repeat(10_001) }).success,
    ).toBe(false);
  });
});

describe('validateValues', () => {
  it('keeps valid known values and reports the rest', () => {
    const r = validateValues(
      {
        'ui.theme': 'light',
        'ui.nope': 1,
        'ui.avatars': 'bogus',
        'tools.diff': { preset: 'meld' },
      },
      'app',
    );
    expect(r.values).toEqual({ 'ui.theme': 'light', 'tools.diff': { preset: 'meld' } });
    expect(
      r.issues
        .map((i) => `${i.key}:${i.reason === 'unknown setting' ? 'unknown' : 'invalid'}`)
        .sort(),
    ).toEqual(['ui.avatars:invalid', 'ui.nope:unknown']);
  });

  it('applies zod defaults and strips nothing valid', () => {
    expect(validateValues({ 'tools.editor': {} }, 'app').values).toEqual({
      'tools.editor': { preset: 'auto' },
    });
  });

  it('rejects keys outside the scope', () => {
    const profile = validateValues({ 'commit.templates': [] }, 'profile');
    expect(profile.issues).toEqual([
      { key: 'commit.templates', reason: 'not allowed in the profile scope' },
    ]);
    const repo = validateValues({ 'ui.theme': 'dark' }, 'repo');
    expect(repo.issues[0]?.reason).toBe('not allowed in the repo scope');
    expect(validateValues({ 'commit.templates': [] }, 'repo').issues).toEqual([]);
  });

  it.each([null, [], 'x', 3, undefined])('rejects a non-object %j', (raw) => {
    expect(validateValues(raw, 'app').issues).toHaveLength(1);
  });

  it('is safe against prototype pollution keys', () => {
    const raw = JSON.parse('{"__proto__":{"polluted":true},"constructor":1}') as unknown;
    const r = validateValues(raw, 'app');
    expect(r.issues).toHaveLength(2);
    expect(({} as Record<string, unknown>)['polluted']).toBeUndefined();
  });

  it('strict form returns Err with the issues in details', () => {
    const r = validateValuesStrict({ 'ui.theme': 'light', bad: 1 }, 'app');
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(!r.ok && r.error.details['issues']).toEqual([{ key: 'bad', reason: 'unknown setting' }]);
    expect(validateValuesStrict({ 'ui.theme': 'light' }, 'app')).toEqual({
      ok: true,
      value: { 'ui.theme': 'light' },
    });
  });

  it('schema version constant is 1', () => {
    expect(SETTINGS_SCHEMA_VERSION).toBe(1);
  });
});
