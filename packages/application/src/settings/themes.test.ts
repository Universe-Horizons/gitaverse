import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  builtinTheme,
  builtinThemeIds,
  chooseThemeId,
  customThemeSchema,
  isBuiltinThemeId,
  isSafeColour,
  parseThemeFile,
  resolveTheme,
  themeIdSchema,
  MAX_THEME_COLOURS,
  type CustomTheme,
} from './themes.js';

const file = (o: Record<string, unknown> = {}): string =>
  JSON.stringify({
    id: 'solar',
    name: 'Solar',
    base: 'dark',
    colors: { '--ga-bg': '#002b36' },
    ...o,
  });

describe('built-in themes', () => {
  it('provide light, dark and high-contrast with the same variables', () => {
    expect(builtinThemeIds).toEqual(['light', 'dark', 'high-contrast']);
    const keys = builtinThemeIds.map((id) => Object.keys(builtinTheme(id).colors).sort());
    expect(keys[1]).toEqual(keys[0]);
    expect(keys[2]).toEqual(keys[0]);
    expect(keys[0]?.length).toBeGreaterThanOrEqual(10);
  });

  it('only use safe colours', () => {
    for (const id of builtinThemeIds) {
      for (const [name, v] of Object.entries(builtinTheme(id).colors)) {
        expect(name).toMatch(/^--[a-z]/);
        expect(isSafeColour(v)).toBe(true);
      }
    }
  });

  it('high contrast has black background, white foreground and a strong border', () => {
    const c = builtinTheme('high-contrast').colors;
    expect(c['--ga-bg']).toBe('#000000');
    expect(c['--ga-fg']).toBe('#ffffff');
    expect(c['--ga-border']).toBe('#ffffff');
  });
});

describe('isSafeColour', () => {
  it.each([
    '#fff',
    '#FFFA',
    '#00ff00',
    '#00ff0080',
    'rgb(1, 2, 3)',
    'rgba(0,0,0,.5)',
    'hsl(120deg 50% 50%)',
    'rgb(0 0 0 / 50%)',
    'transparent',
    'currentColor',
  ])('accepts %s', (v) => {
    expect(isSafeColour(v)).toBe(true);
  });

  it.each([
    'url(http://evil/x)',
    'red; background: url(x)',
    '#12',
    '#12345',
    'rgb(var(--x))',
    'expression(alert(1))',
    '}</style><script>',
    'rgb(1,2,3) !important',
    '/* c */ #fff',
    'red',
    '',
    `#${'a'.repeat(100)}`,
    'calc(1+2)',
  ])('rejects %j', (v) => {
    expect(isSafeColour(v)).toBe(false);
  });
});

describe('parseThemeFile', () => {
  it('parses a JSONC theme file with comments', () => {
    const r = parseThemeFile(
      `// my theme\n{"id":"solar","name":"Solar","base":"dark","colors":{"--ga-bg":"#002b36", /* x */},}`,
    );
    expect(r.ok && r.value.id).toBe('solar');
  });

  it('rejects built-in ids', () => {
    for (const id of builtinThemeIds) {
      const r = parseThemeFile(file({ id }));
      expect(!r.ok && r.error.message.key).toBe('error.settings.theme-reserved');
    }
  });

  it.each([
    ['bad id', { id: 'Has Space' }],
    ['empty name', { name: '' }],
    ['bad base', { base: 'sepia' }],
    ['bad variable name', { colors: { 'ga-bg': '#fff' } }],
    ['unsafe colour', { colors: { '--ga-bg': 'url(x)' } }],
    ['extra key', { extra: 1 }],
  ])('rejects %s', (_n, patch) => {
    const r = parseThemeFile(file(patch));
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
  });

  it('rejects too many colours', () => {
    const colors: Record<string, string> = {};
    for (let i = 0; i <= MAX_THEME_COLOURS; i++)
      colors[`--c${String(i).replace(/\d/g, (d) => 'abcdefghij'[Number(d)] ?? 'a')}`] = '#000';
    const r = parseThemeFile(file({ colors }));
    expect(r.ok).toBe(false);
  });

  it('reports malformed JSON as ParseError', () => {
    const r = parseThemeFile('{ nope');
    expect(!r.ok && r.error.code).toBe('ParseError');
  });
});

describe('resolveTheme', () => {
  const custom: CustomTheme = customThemeSchema.parse({
    id: 'solar',
    name: 'Solar',
    base: 'light',
    colors: { '--ga-bg': '#fdf6e3', '--ga-extra': '#123456' },
  });

  it('merges custom colours over the base palette', () => {
    const t = resolveTheme('solar', [custom]);
    expect(t.builtin).toBe(false);
    expect(t.base).toBe('light');
    expect(t.colors['--ga-bg']).toBe('#fdf6e3');
    expect(t.colors['--ga-fg']).toBe(builtinTheme('light').colors['--ga-fg']);
    expect(t.colors['--ga-extra']).toBe('#123456');
  });

  it('returns built-ins by id', () => {
    expect(resolveTheme('dark', [custom]).builtin).toBe(true);
  });

  it('falls back for an unknown id', () => {
    expect(resolveTheme('gone', [custom]).id).toBe('dark');
    expect(resolveTheme('gone', [custom], 'light').id).toBe('light');
  });

  it('isBuiltinThemeId', () => {
    expect(isBuiltinThemeId('dark')).toBe(true);
    expect(isBuiltinThemeId('solar')).toBe(false);
  });
});

describe('chooseThemeId', () => {
  const base = {
    theme: 'high-contrast',
    themeSync: false,
    themeLight: 'light',
    themeDark: 'solar',
  };
  it('uses the explicit theme without sync', () => {
    expect(chooseThemeId(base, 'dark')).toBe('high-contrast');
    expect(chooseThemeId(base, 'light')).toBe('high-contrast');
  });
  it('follows the OS with sync', () => {
    expect(chooseThemeId({ ...base, themeSync: true }, 'dark')).toBe('solar');
    expect(chooseThemeId({ ...base, themeSync: true }, 'light')).toBe('light');
  });
});

describe('themeIdSchema', () => {
  it('accepts slugs and rejects others', () => {
    fc.assert(
      fc.property(
        fc.stringMatching(/^[a-z0-9][a-z0-9._-]{0,20}$/),
        (s) => themeIdSchema.safeParse(s).success,
      ),
    );
    for (const bad of ['', '-x', 'A', 'a b', 'a/b', 'x'.repeat(65)]) {
      expect(themeIdSchema.safeParse(bad).success).toBe(false);
    }
  });
});
