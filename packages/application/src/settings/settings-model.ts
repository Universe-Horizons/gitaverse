/**
 * The typed settings catalogue (M-43): every setting has a dotted key, a zod schema, a default
 * and the scopes it may be set in. Precedence when reading: default < app < profile < repo.
 */
import { z } from 'zod';

import { err, ok, type Result } from '@git-averse/kernel';

import { parseCommandTemplate } from './command-template.js';
import { invalid } from './internal/errors.js';
import { themeIdSchema } from './themes.js';

/** Schema version of every settings document written by this build. */
export const SETTINGS_SCHEMA_VERSION = 1;

/** External tool kinds that can be launched (F-036, F-097, F-137, F-143). */
export const toolKinds = ['diff', 'merge', 'editor', 'terminal', 'fileManager'] as const;
export type ToolKind = (typeof toolKinds)[number];

/** Severities of notifications, least to most severe (F-146). */
export const notificationSeverities = ['info', 'success', 'warning', 'error'] as const;
export type NotificationSeverity = (typeof notificationSeverities)[number];

/** Where a notification is shown. */
export const notificationRoutes = ['toast', 'desktop', 'both', 'none'] as const;
export type NotificationRoute = (typeof notificationRoutes)[number];

/**
 * The tool a user picked: `auto` (the platform default, the first detected editor, or git's
 * configured tool for diff and merge), a preset id, or `custom` with a command template.
 */
export const toolSelectionSchema = z
  .object({
    preset: z
      .string()
      .regex(/^[a-z0-9][a-z0-9-]{0,40}$/, 'invalid preset id')
      .default('auto'),
    template: z.string().max(2000).optional(),
  })
  .strict()
  .superRefine((v, ctx) => {
    if (v.preset === 'custom') {
      if (v.template === undefined) {
        ctx.addIssue({ code: 'custom', message: 'a custom tool needs a command template' });
        return;
      }
      const parsed = parseCommandTemplate(v.template);
      if (!parsed.ok) {
        ctx.addIssue({ code: 'custom', message: parsed.error.message.fallback });
      }
    } else if (v.template !== undefined) {
      ctx.addIssue({ code: 'custom', message: 'a template is only allowed for a custom tool' });
    }
  })
  .readonly();
export type ToolSelection = z.infer<typeof toolSelectionSchema>;

/** A commit message template (F-061 style templates, stored locally). */
export const commitTemplateSchema = z
  .object({
    id: z.string().regex(/^[a-z0-9][a-z0-9-]{0,62}$/, 'invalid template id'),
    name: z.string().min(1).max(100),
    body: z.string().max(10_000),
  })
  .strict()
  .readonly();
export type CommitTemplate = z.infer<typeof commitTemplateSchema>;

const languageSchema = z
  .string()
  .max(35)
  .refine((v) => {
    if (v === 'system') return true;
    try {
      return Intl.getCanonicalLocales(v).length === 1;
    } catch {
      // Intl throws RangeError for a malformed tag: that is the validation result.
      return false;
    }
  }, 'invalid language tag');

/** Metadata of one setting. */
export interface SettingDefinition<S extends z.ZodTypeAny = z.ZodTypeAny> {
  readonly schema: S;
  readonly defaultValue: z.output<S>;
  /** May a profile override it? */
  readonly profile: boolean;
  /** May a repository override it? */
  readonly repo: boolean;
}

function def<S extends z.ZodTypeAny>(
  schema: S,
  defaultValue: z.output<S>,
  scopes: { readonly profile?: boolean; readonly repo?: boolean } = {},
): SettingDefinition<S> {
  return { schema, defaultValue, profile: scopes.profile ?? false, repo: scopes.repo ?? false };
}

const noStrings: readonly string[] = [];
const noTemplates: readonly CommitTemplate[] = [];
const noTemplateId: string | null = null;
const defaultRoutes: Readonly<Record<NotificationSeverity, NotificationRoute>> = {
  info: 'toast',
  success: 'toast',
  warning: 'toast',
  error: 'both',
};

const tool = def(toolSelectionSchema, { preset: 'auto' }, { profile: true, repo: true });

/** All settings. Adding a key is additive; removing or retyping one needs a migration. */
export const settingDefinitions = {
  'ui.theme': def(themeIdSchema, 'dark', { profile: true }),
  'ui.themeSync': def(z.boolean(), false, { profile: true }),
  'ui.themeLight': def(themeIdSchema, 'light', { profile: true }),
  'ui.themeDark': def(themeIdSchema, 'dark', { profile: true }),
  'ui.avatars': def(z.enum(['avatars', 'initials']), 'avatars', { profile: true }),
  'ui.notificationPosition': def(
    z.enum(['top-left', 'top-right', 'bottom-left', 'bottom-right']),
    'bottom-right',
    { profile: true },
  ),
  'ui.hiddenPanels': def(
    z
      .array(z.string().regex(/^[a-z0-9][a-z0-9.-]{0,40}$/))
      .max(50)
      .readonly(),
    noStrings,
    { profile: true },
  ),
  'locale.language': def(languageSchema, 'system', { profile: true }),
  'locale.dateFormat': def(z.enum(['locale', 'iso', 'relative']), 'locale', { profile: true }),
  'locale.timeFormat': def(z.enum(['locale', '12h', '24h']), 'locale', { profile: true }),
  'locale.timeZone': def(z.enum(['local', 'utc']), 'local', { profile: true }),
  'tools.diff': tool,
  'tools.merge': tool,
  'tools.editor': tool,
  'tools.terminal': tool,
  'tools.fileManager': tool,
  'commit.templates': def(z.array(commitTemplateSchema).max(100).readonly(), noTemplates, {
    repo: true,
  }),
  'commit.defaultTemplateId': def(z.string().max(63).nullable(), noTemplateId, {
    repo: true,
  }),
  'notifications.enabled': def(z.boolean(), true, { profile: true }),
  'notifications.minSeverity': def(z.enum(notificationSeverities), 'info', { profile: true }),
  'notifications.routes': def(
    z
      .object({
        info: z.enum(notificationRoutes),
        success: z.enum(notificationRoutes),
        warning: z.enum(notificationRoutes),
        error: z.enum(notificationRoutes),
      })
      .strict()
      .readonly(),
    defaultRoutes,
    { profile: true },
  ),
  'notifications.dedupeWindowMs': def(z.number().int().min(0).max(3_600_000), 5000, {
    profile: true,
  }),
  'notifications.mutedSources': def(
    z.array(z.string().min(1).max(100)).max(200).readonly(),
    noStrings,
    { profile: true },
  ),
} as const;

/** A setting key such as `ui.theme`. */
export type SettingKey = keyof typeof settingDefinitions;

/** The value type of setting `K`. */
export type SettingValue<K extends SettingKey> = z.output<(typeof settingDefinitions)[K]['schema']>;

/** Every key, for iteration. */
// Object.keys of a const object literal yields exactly its keys.
export const settingKeys = Object.keys(settingDefinitions) as readonly SettingKey[]; // keys of a const object literal

/** True when `key` is a known setting. */
export function isSettingKey(key: string): key is SettingKey {
  return Object.prototype.hasOwnProperty.call(settingDefinitions, key);
}

/** Where a setting's effective value came from. */
export type SettingOrigin = 'default' | 'app' | 'profile' | 'repo';

/** One validation finding of a settings document. */
export interface SettingsIssue {
  readonly key: string;
  readonly reason: string;
}

/** A settings values record: the sparse overrides of one scope, keyed by dotted key. */
export type SettingValues = Readonly<Record<string, unknown>>;

/** Validated overrides of a scope plus what was rejected. */
export interface SettingsValidation {
  readonly values: SettingValues;
  readonly issues: readonly SettingsIssue[];
}

/**
 * Validates a values record against the catalogue. Unknown keys and invalid values are
 * reported and left out; `scope` additionally rejects keys that may not be set there.
 * Parsed (defaulted, stripped) values are returned.
 */
export function validateValues(
  raw: unknown,
  scope: 'app' | 'profile' | 'repo',
): SettingsValidation {
  const issues: SettingsIssue[] = [];
  const values: Record<string, unknown> = {};
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) {
    return { values, issues: [{ key: '', reason: 'values must be an object' }] };
  }
  for (const [key, value] of Object.entries(raw)) {
    if (!isSettingKey(key)) {
      issues.push({ key, reason: 'unknown setting' });
      continue;
    }
    const d: SettingDefinition = settingDefinitions[key];
    if ((scope === 'profile' && !d.profile) || (scope === 'repo' && !d.repo)) {
      issues.push({ key, reason: `not allowed in the ${scope} scope` });
      continue;
    }
    const parsed = d.schema.safeParse(value);
    if (!parsed.success) {
      issues.push({ key, reason: parsed.error.issues[0]?.message ?? 'invalid value' });
      continue;
    }
    values[key] = parsed.data;
  }
  return { values, issues };
}

/** Strict form of {@link validateValues}: Err `InvalidArgument` listing every issue. */
export function validateValuesStrict(
  raw: unknown,
  scope: 'app' | 'profile' | 'repo',
): Result<SettingValues> {
  const r = validateValues(raw, scope);
  if (r.issues.length > 0) {
    const first = r.issues[0];
    return err(
      invalid(
        'invalid-values',
        'The settings are not valid ({count} problems); first: {key}: {reason}',
        { count: r.issues.length, key: first?.key ?? '', reason: first?.reason ?? '' },
        { issues: r.issues },
      ),
    );
  }
  return ok(r.values);
}

/** The stored shape of the app and profile settings documents. */
export const settingsDocumentSchema = z
  .object({
    schemaVersion: z.number().int().min(1),
    values: z.record(z.unknown()),
  })
  .strict()
  .readonly();
export type SettingsDocument = z.infer<typeof settingsDocumentSchema>;
