/**
 * Themes as data (F-136, F-139, F-140): built-in light, dark and high-contrast palettes, custom
 * theme files (JSONC, CSS-variable colours) and the choice between them, including OS sync.
 */
import { z } from 'zod';

import { err, ok, type Result } from '@git-averse/kernel';

import { invalid } from './internal/errors.js';
import { parseJsonc } from './jsonc.js';

/** Built-in theme ids; also the `base` palettes custom themes extend. */
export const builtinThemeIds = ['light', 'dark', 'high-contrast'] as const;
export type BuiltinThemeId = (typeof builtinThemeIds)[number];

/** A theme id: lowercase letters, digits, `.`, `_` and `-`. */
export const themeIdSchema = z.string().regex(/^[a-z0-9][a-z0-9._-]{0,63}$/, 'invalid theme id');

/** Maximum custom themes and colours per theme. */
export const MAX_CUSTOM_THEMES = 200;
export const MAX_THEME_COLOURS = 500;

const hex = /^#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;
const fn = /^(?:rgb|rgba|hsl|hsla)\(\s*[-+0-9.%\s,/deg]+\)$/i;
const keywords: ReadonlySet<string> = new Set(['transparent', 'currentcolor']);

/**
 * True for a colour value that is safe to emit into a CSS custom property: hex, `rgb()`,
 * `rgba()`, `hsl()`, `hsla()` with numeric arguments only, or `transparent` / `currentColor`.
 * Everything else (`url(...)`, `;`, braces, comments, `var()`) is rejected so a theme file
 * cannot inject CSS.
 */
export function isSafeColour(value: string): boolean {
  const v = value.trim();
  if (v.length > 64) return false;
  return hex.test(v) || fn.test(v) || keywords.has(v.toLowerCase());
}

const colourName = z.string().regex(/^--[a-z][a-z0-9-]{0,63}$/, 'invalid colour variable name');
const colourValue = z.string().refine(isSafeColour, 'unsupported colour value');

/** A custom theme file / record. */
export const customThemeSchema = z
  .object({
    id: themeIdSchema,
    name: z.string().min(1).max(100),
    base: z.enum(builtinThemeIds),
    colors: z
      .record(colourName, colourValue)
      .refine((c) => Object.keys(c).length <= MAX_THEME_COLOURS, 'too many colours')
      .readonly(),
  })
  .strict()
  .readonly();
export type CustomTheme = z.infer<typeof customThemeSchema>;

/** A theme with every variable resolved. */
export interface ResolvedTheme {
  readonly id: string;
  readonly name: string;
  readonly base: BuiltinThemeId;
  readonly builtin: boolean;
  readonly colors: Readonly<Record<string, string>>;
}

const palette = (c: Readonly<Record<string, string>>): Readonly<Record<string, string>> => c;

const builtinColours: Readonly<Record<BuiltinThemeId, Readonly<Record<string, string>>>> = {
  light: palette({
    '--ga-bg': '#ffffff',
    '--ga-bg-subtle': '#f5f6f8',
    '--ga-fg': '#1f2328',
    '--ga-fg-muted': '#59636e',
    '--ga-border': '#d1d9e0',
    '--ga-accent': '#0969da',
    '--ga-accent-fg': '#ffffff',
    '--ga-added': '#1a7f37',
    '--ga-removed': '#cf222e',
    '--ga-modified': '#9a6700',
    '--ga-conflict': '#bc4c00',
    '--ga-selection': '#ddf4ff',
    '--ga-focus': '#0969da',
  }),
  dark: palette({
    '--ga-bg': '#0d1117',
    '--ga-bg-subtle': '#161b22',
    '--ga-fg': '#e6edf3',
    '--ga-fg-muted': '#8d96a0',
    '--ga-border': '#30363d',
    '--ga-accent': '#4493f8',
    '--ga-accent-fg': '#0d1117',
    '--ga-added': '#3fb950',
    '--ga-removed': '#f85149',
    '--ga-modified': '#d29922',
    '--ga-conflict': '#db6d28',
    '--ga-selection': '#1f3a5f',
    '--ga-focus': '#4493f8',
  }),
  'high-contrast': palette({
    '--ga-bg': '#000000',
    '--ga-bg-subtle': '#0a0a0a',
    '--ga-fg': '#ffffff',
    '--ga-fg-muted': '#d0d0d0',
    '--ga-border': '#ffffff',
    '--ga-accent': '#71b7ff',
    '--ga-accent-fg': '#000000',
    '--ga-added': '#26ff6a',
    '--ga-removed': '#ff6a69',
    '--ga-modified': '#f0b72f',
    '--ga-conflict': '#ffa657',
    '--ga-selection': '#00305f',
    '--ga-focus': '#ffd33d',
  }),
};

const builtinNames: Readonly<Record<BuiltinThemeId, string>> = {
  light: 'Light',
  dark: 'Dark',
  'high-contrast': 'High contrast',
};

/** True when `id` names a built-in theme. */
export function isBuiltinThemeId(id: string): id is BuiltinThemeId {
  // Widening the literal tuple to string[] only to test membership.
  return (builtinThemeIds as readonly string[]).includes(id);
}

/** A built-in theme with its full palette. */
export function builtinTheme(id: BuiltinThemeId): ResolvedTheme {
  return { id, name: builtinNames[id], base: id, builtin: true, colors: builtinColours[id] };
}

/**
 * Parses and validates a theme file (JSONC). A custom theme may not reuse a built-in id.
 *
 * @returns Err `ParseError` for malformed JSONC, `InvalidArgument` for an invalid theme.
 */
export function parseThemeFile(text: string): Result<CustomTheme> {
  const json = parseJsonc(text, 'theme');
  if (!json.ok) return json;
  const parsed = customThemeSchema.safeParse(json.value);
  if (!parsed.success) {
    const issue = parsed.error.issues[0];
    return err(
      invalid('theme', 'The theme is not valid: {reason}', {
        reason: `${issue?.path.join('.') ?? ''} ${issue?.message ?? 'invalid'}`
          .trim()
          .slice(0, 200),
      }),
    );
  }
  if (isBuiltinThemeId(parsed.data.id)) {
    return err(
      invalid('theme-reserved', 'The theme id "{id}" is reserved.', { id: parsed.data.id }),
    );
  }
  return ok(parsed.data);
}

/**
 * Resolves a theme id against the custom themes. An unknown id (for instance a removed custom
 * theme) falls back to the built-in `fallback`.
 */
export function resolveTheme(
  id: string,
  customs: readonly CustomTheme[],
  fallback: BuiltinThemeId = 'dark',
): ResolvedTheme {
  if (isBuiltinThemeId(id)) return builtinTheme(id);
  const custom = customs.find((t) => t.id === id);
  if (custom === undefined) return builtinTheme(fallback);
  return {
    id: custom.id,
    name: custom.name,
    base: custom.base,
    builtin: false,
    colors: { ...builtinColours[custom.base], ...custom.colors },
  };
}

/** The OS colour scheme as reported by the host. */
export type SystemColourScheme = 'light' | 'dark';

/** Theme-related settings, as returned by `SettingsService.get`. */
export interface ThemeChoice {
  readonly theme: string;
  readonly themeSync: boolean;
  readonly themeLight: string;
  readonly themeDark: string;
}

/** The theme id to use: with sync on, the light or dark theme matching the OS scheme. */
export function chooseThemeId(choice: ThemeChoice, system: SystemColourScheme): string {
  if (!choice.themeSync) return choice.theme;
  return system === 'dark' ? choice.themeDark : choice.themeLight;
}
