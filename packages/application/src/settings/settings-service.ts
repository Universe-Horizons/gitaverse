/**
 * `SettingsService`: typed, layered settings plus keybindings and custom themes, persisted as
 * versioned documents (Repository + Memento: documents are copied aside when corrupt).
 */
import { z } from 'zod';

import {
  EventBus,
  type AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort, Platform } from '@git-averse/ports';

import { pathKey } from '../appstate/index.js';

import { DocumentSlot } from './internal/doc-slot.js';
import { abortedError, fail, invalid, sameJson } from './internal/errors.js';
import { parseJsonc } from './jsonc.js';
import {
  defaultKeybindings,
  resolveKeybindings,
  validateUserKeybindings,
  type KeybindingResolution,
} from './keybindings.js';
import {
  SETTINGS_SCHEMA_VERSION,
  isSettingKey,
  settingDefinitions,
  settingsDocumentSchema,
  validateValues,
  validateValuesStrict,
  type SettingDefinition,
  type SettingKey,
  type SettingOrigin,
  type SettingValue,
  type SettingValues,
  type SettingsDocument,
} from './settings-model.js';
import {
  builtinTheme,
  builtinThemeIds,
  chooseThemeId,
  customThemeSchema,
  isBuiltinThemeId,
  parseThemeFile,
  resolveTheme,
  MAX_CUSTOM_THEMES,
  type CustomTheme,
  type ResolvedTheme,
  type SystemColourScheme,
} from './themes.js';

/** Maximum repositories with their own settings (oldest dropped). */
export const REPO_SETTINGS_CAP = 1000;

/** Document names in the store. */
export const settingsDocumentNames = {
  app: 'settings/app',
  repos: 'settings/repos',
  keybindings: 'settings/keybindings',
  themes: 'settings/themes',
} as const;

/** The part of the configuration a change touched. */
export type SettingsChangeScope = 'app' | 'repo' | 'profile' | 'keybindings' | 'themes';

/** Events of {@link SettingsService}. */
export interface SettingsEvents {
  /** Fired after every change, local or external. `keys` is empty when not key-addressed. */
  'settings.changed': {
    readonly scope: SettingsChangeScope;
    readonly keys: readonly string[];
    /** Set for `repo` changes. */
    readonly repo?: string;
  };
}

/** Dependencies of {@link SettingsService}. */
export interface SettingsServiceDeps {
  readonly store: DocumentStorePort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** Used to resolve `mod` in keybindings. */
  readonly platform: Platform;
  /** Ids of the commands the host knows, to flag unknown ones in the user keybindings. */
  readonly knownCommands?: () => Iterable<string>;
}

/** Options of reads. */
export interface SettingsReadOptions {
  /** Repository path whose overrides apply. */
  readonly repo?: string;
}

/** Options of writes: `repo` writes into that repository's overrides instead of the app scope. */
export interface SettingsWriteOptions extends CallOptions {
  readonly repo?: string;
}

/** A value and where it came from. */
export interface ResolvedSetting<K extends SettingKey> {
  readonly value: SettingValue<K>;
  readonly origin: SettingOrigin;
}

const reposDocumentSchema = z
  .object({
    schemaVersion: z.number().int().min(1),
    repos: z
      .array(z.object({ key: z.string().min(1).max(4096), values: z.record(z.unknown()) }).strict())
      .max(REPO_SETTINGS_CAP + 100),
  })
  .strict();
type ReposDocument = z.infer<typeof reposDocumentSchema>;

const keybindingsDocumentSchema = z
  .object({ schemaVersion: z.number().int().min(1), bindings: z.array(z.unknown()).max(5000) })
  .strict();
type KeybindingsDocument = z.infer<typeof keybindingsDocumentSchema>;

const themesDocumentSchema = z
  .object({
    schemaVersion: z.number().int().min(1),
    themes: z.array(z.unknown()).max(MAX_CUSTOM_THEMES + 50),
  })
  .strict();
type ThemesDocument = z.infer<typeof themesDocumentSchema>;

function changedKeys(a: SettingValues, b: SettingValues): string[] {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].filter((k) => !sameJson(a[k], b[k])).sort();
}

/**
 * Layered settings. Reads are synchronous (state is loaded by {@link load}); writes are
 * validated against the catalogue and persisted before the in-memory state changes.
 */
export class SettingsService {
  /** `settings.changed` fires after every change. */
  readonly events = new EventBus<SettingsEvents>();

  readonly #platform: Platform;
  readonly #log: Logger;
  readonly #knownCommands: (() => Iterable<string>) | undefined;
  readonly #app: DocumentSlot<SettingsDocument>;
  readonly #repos: DocumentSlot<ReposDocument>;
  readonly #keys: DocumentSlot<KeybindingsDocument>;
  readonly #themes: DocumentSlot<ThemesDocument>;

  #appValues: SettingValues = {};
  #repoValues = new Map<string, SettingValues>();
  #profileValues: SettingValues = {};
  #customThemes: readonly CustomTheme[] = [];
  #resolution: KeybindingResolution | undefined;
  #disposed = false;

  constructor(deps: SettingsServiceDeps) {
    this.#platform = deps.platform;
    this.#log = deps.logger.child({ module: 'settings' });
    this.#knownCommands = deps.knownCommands;
    const base = { store: deps.store, clock: deps.clock, logger: deps.logger };
    this.#app = new DocumentSlot({
      ...base,
      name: settingsDocumentNames.app,
      label: 'settings',
      // The schema parses exactly SettingsDocument; zod's readonly wrapper only changes the nominal type.
      schema: settingsDocumentSchema as z.ZodType<SettingsDocument, z.ZodTypeDef, unknown>,
      empty: () => ({ schemaVersion: SETTINGS_SCHEMA_VERSION, values: {} }),
      currentVersion: SETTINGS_SCHEMA_VERSION,
    });
    this.#repos = new DocumentSlot({
      ...base,
      name: settingsDocumentNames.repos,
      label: 'repository settings',
      schema: reposDocumentSchema,
      empty: () => ({ schemaVersion: SETTINGS_SCHEMA_VERSION, repos: [] }),
      currentVersion: SETTINGS_SCHEMA_VERSION,
    });
    this.#keys = new DocumentSlot({
      ...base,
      name: settingsDocumentNames.keybindings,
      label: 'keybindings',
      schema: keybindingsDocumentSchema,
      empty: () => ({ schemaVersion: SETTINGS_SCHEMA_VERSION, bindings: [] }),
      currentVersion: SETTINGS_SCHEMA_VERSION,
    });
    this.#themes = new DocumentSlot({
      ...base,
      name: settingsDocumentNames.themes,
      label: 'themes',
      schema: themesDocumentSchema,
      empty: () => ({ schemaVersion: SETTINGS_SCHEMA_VERSION, themes: [] }),
      currentVersion: SETTINGS_SCHEMA_VERSION,
    });
  }

  /**
   * Reads every document and starts watching the store for external changes (for instance a
   * hand-edited keybindings file: live reload).
   *
   * @returns Err `Cancelled`, `Io`, or the first `ParseError` / `Unsupported` of an unusable
   * document (the others are loaded and the service works with defaults for that one).
   */
  async load(o?: CallOptions): AsyncResult<void> {
    let problem: Result<never> | undefined;
    for (const slot of [this.#app, this.#repos, this.#keys, this.#themes] as const) {
      const cancelled = abortedError(o);
      if (cancelled !== undefined) return err(cancelled);
      const r = await slot.load(o);
      if (!r.ok) {
        if (r.error.code === 'ParseError' || r.error.code === 'Unsupported') problem ??= r;
        else return r;
      }
    }
    this.#refreshAll();
    this.#startWatching();
    for (const scope of ['app', 'keybindings', 'themes'] as const) {
      this.#emit({ scope, keys: [] });
    }
    return problem ?? ok(undefined);
  }

  /** Stops watching and drops listeners. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    for (const s of [this.#app, this.#repos, this.#keys, this.#themes]) s.dispose();
    this.events.clear();
  }

  /** The effective value of `key` (default < app < profile < repo). */
  get<K extends SettingKey>(key: K, o?: SettingsReadOptions): SettingValue<K> {
    return this.getResolved(key, o).value;
  }

  /** The effective value and the scope it comes from. */
  getResolved<K extends SettingKey>(key: K, o?: SettingsReadOptions): ResolvedSetting<K> {
    const d: SettingDefinition = settingDefinitions[key];
    const repoValues = o?.repo === undefined ? undefined : this.#repoValues.get(pathKey(o.repo));
    const layers: readonly (readonly [SettingOrigin, SettingValues | undefined, boolean])[] = [
      ['repo', repoValues, d.repo],
      ['profile', this.#profileValues, d.profile],
      ['app', this.#appValues, true],
    ];
    for (const [origin, values, allowed] of layers) {
      if (allowed && values !== undefined && Object.prototype.hasOwnProperty.call(values, key)) {
        // Layer values were validated against this key's schema when they were loaded or set.
        return { value: values[key] as SettingValue<K>, origin };
      }
    }
    // The default is typed by the catalogue (checked by a unit test for every key).
    return { value: d.defaultValue as SettingValue<K>, origin: 'default' };
  }

  /**
   * Stores `value` for `key` in the app scope, or in the repository's overrides when
   * `o.repo` is given (only for keys that allow it).
   *
   * @returns Err `InvalidArgument` for an invalid value or a key not allowed in the scope.
   */
  set<K extends SettingKey>(
    key: K,
    value: SettingValue<K>,
    o?: SettingsWriteOptions,
  ): AsyncResult<void> {
    return this.setByKey(key, value, o);
  }

  /** Like {@link set} for untyped input (API requests): the key and value are validated at run time. */
  async setByKey(key: string, value: unknown, o?: SettingsWriteOptions): AsyncResult<void> {
    if (!isSettingKey(key)) {
      return err(invalid('unknown-key', 'Unknown setting {key}.', { key: key.slice(0, 100) }));
    }
    const d: SettingDefinition = settingDefinitions[key];
    if (o?.repo !== undefined && !d.repo) {
      return err(invalid('scope', 'The setting {key} cannot be set per repository.', { key }));
    }
    const parsed = d.schema.safeParse(value);
    if (!parsed.success) {
      return err(
        invalid('invalid-value', 'The value of {key} is not valid: {reason}', {
          key,
          reason: parsed.error.issues[0]?.message ?? 'invalid',
        }),
      );
    }
    const data: unknown = parsed.data;
    return this.#writeValues(o, (values) => ({ ...values, [key]: data }), key);
  }

  /** Removes the override of `key` in the scope (the next scope or the default applies again). */
  async reset(key: SettingKey, o?: SettingsWriteOptions): AsyncResult<void> {
    return this.#writeValues(
      o,
      (values) => {
        return Object.fromEntries(Object.entries(values).filter(([k]) => k !== key));
      },
      key,
    );
  }

  /**
   * Checks a settings document (for import or hand edits) without applying it.
   *
   * @returns the document with parsed values; Err `InvalidArgument` listing the invalid or
   * unknown keys in `details.issues`, `Unsupported` for a newer `schemaVersion`.
   */
  validate(doc: unknown): Result<SettingsDocument> {
    const shape = settingsDocumentSchema.safeParse(doc);
    if (!shape.success) {
      return err(
        invalid('invalid-document', 'The settings document is not valid: {reason}', {
          reason: shape.error.issues[0]?.message ?? 'invalid',
        }),
      );
    }
    if (shape.data.schemaVersion > SETTINGS_SCHEMA_VERSION) {
      return err(
        fail(
          'Unsupported',
          'newer-document',
          'The saved {label} was written by a newer version of the application.',
          {
            label: 'settings',
          },
        ),
      );
    }
    const values = validateValuesStrict(shape.data.values, 'app');
    if (!values.ok) return values;
    return ok({ schemaVersion: SETTINGS_SCHEMA_VERSION, values: values.value });
  }

  /** Replaces the overrides coming from the active profile (called by `ProfileService`). */
  setProfileLayer(values: SettingValues): void {
    const checked = validateValues(values, 'profile');
    if (checked.issues.length > 0) {
      this.#log.warn('profile preferences contain invalid entries', {
        keys: checked.issues.map((i) => i.key),
      });
    }
    const keys = changedKeys(this.#profileValues, checked.values);
    this.#profileValues = checked.values;
    if (keys.length > 0) this.#emit({ scope: 'profile', keys });
  }

  /** Keybindings as data (F-135, F-138). */
  readonly keybindings = {
    /** The user's entries exactly as stored (may contain invalid ones). */
    user: (): readonly unknown[] => this.#keys.value.bindings,
    /** Defaults plus user entries, with conflicts and rejected entries. */
    resolve: (): KeybindingResolution => {
      this.#resolution ??= resolveKeybindings(
        defaultKeybindings,
        this.#keys.value.bindings,
        this.#platform,
      );
      return this.#resolution;
    },
    /** User bindings whose command the host does not know (empty without `knownCommands`). */
    unknownCommands: (): readonly string[] => {
      if (this.#knownCommands === undefined) return [];
      const known = new Set(this.#knownCommands());
      const out = new Set<string>();
      for (const b of this.keybindings.resolve().bindings) {
        if (b.source === 'user' && !known.has(b.command)) out.add(b.command);
      }
      return [...out].sort();
    },
    /** Replaces the user entries; every entry must be valid (conflicts are allowed and reported). */
    setUser: async (list: readonly unknown[], o?: CallOptions): AsyncResult<void> => {
      const valid = validateUserKeybindings(list, this.#platform);
      if (!valid.ok) return valid;
      const r = await this.#keys.update((doc) => ok({ ...doc, bindings: [...valid.value] }), o);
      if (!r.ok) return r;
      if (r.value) this.#afterKeybindings();
      return ok(undefined);
    },
    /** Imports a `keybindings.json` text (JSONC array) and returns the resulting resolution. */
    importJsonc: async (text: string, o?: CallOptions): AsyncResult<KeybindingResolution> => {
      const parsed = parseJsonc(text, 'keybindings');
      if (!parsed.ok) return parsed;
      if (!Array.isArray(parsed.value)) {
        return err(invalid('keybindings-file', 'The keybindings file must contain a JSON array.'));
      }
      const set = await this.keybindings.setUser(parsed.value as unknown[], o); // Array.isArray narrows to any[]
      if (!set.ok) return set;
      return ok(this.keybindings.resolve());
    },
    /** The user entries as a JSONC document (with a comment header) for editing. */
    exportJsonc: (): string =>
      `// Git-Averse keybindings: entries override the defaults; "-command" removes a binding.\n${JSON.stringify(this.#keys.value.bindings, null, 2)}\n`,
  };

  /** Built-in and custom themes (F-136, F-139, F-140). */
  readonly themes = {
    /** Valid custom themes. */
    custom: (): readonly CustomTheme[] => this.#customThemes,
    /** Every selectable theme: built-ins first. */
    list: (): readonly {
      readonly id: string;
      readonly name: string;
      readonly builtin: boolean;
    }[] => [
      ...builtinThemeIds.map((id) => {
        const t = builtinTheme(id);
        return { id: t.id, name: t.name, builtin: true };
      }),
      ...this.#customThemes.map((t) => ({ id: t.id, name: t.name, builtin: false })),
    ],
    /** The theme with that id (a built-in `dark` for an unknown id). */
    resolve: (id: string): ResolvedTheme => resolveTheme(id, this.#customThemes),
    /** The theme to show now: honours `ui.themeSync` and the OS scheme. */
    active: (system: SystemColourScheme, o?: SettingsReadOptions): ResolvedTheme =>
      resolveTheme(
        chooseThemeId(
          {
            theme: this.get('ui.theme', o),
            themeSync: this.get('ui.themeSync', o),
            themeLight: this.get('ui.themeLight', o),
            themeDark: this.get('ui.themeDark', o),
          },
          system,
        ),
        this.#customThemes,
      ),
    /** Adds or replaces (by id) a custom theme from a JSONC theme file. */
    importFile: async (text: string, o?: CallOptions): AsyncResult<CustomTheme> => {
      const theme = parseThemeFile(text);
      if (!theme.ok) return theme;
      const r = await this.#themes.update((doc) => {
        const others = doc.themes.filter((t) => idOf(t) !== theme.value.id);
        if (others.length >= MAX_CUSTOM_THEMES) {
          return err(
            invalid('too-many-themes', 'At most {max} custom themes are supported.', {
              max: MAX_CUSTOM_THEMES,
            }),
          );
        }
        return ok({ ...doc, themes: [...others, theme.value] });
      }, o);
      if (!r.ok) return r;
      if (r.value) this.#afterThemes();
      return ok(theme.value);
    },
    /** Removes a custom theme; unknown ids and built-ins are `InvalidArgument` / ignored. */
    remove: async (id: string, o?: CallOptions): AsyncResult<void> => {
      if (isBuiltinThemeId(id)) {
        return err(invalid('theme-reserved', 'The theme id "{id}" is reserved.', { id }));
      }
      const r = await this.#themes.update(
        (doc) => ok({ ...doc, themes: doc.themes.filter((t) => idOf(t) !== id) }),
        o,
      );
      if (!r.ok) return r;
      if (r.value) this.#afterThemes();
      return ok(undefined);
    },
  };

  async #writeValues(
    o: SettingsWriteOptions | undefined,
    change: (values: SettingValues) => SettingValues,
    key: string,
  ): AsyncResult<void> {
    if (o?.repo === undefined) {
      const r = await this.#app.update((doc) => ok({ ...doc, values: change(doc.values) }), o);
      if (!r.ok) return r;
      if (r.value) {
        this.#refreshApp();
        this.#emit({ scope: 'app', keys: [key] });
      }
      return ok(undefined);
    }
    const repo = o.repo.trim();
    if (repo === '') return err(invalid('repo', 'A repository path must not be empty.'));
    const rk = pathKey(repo);
    const r = await this.#repos.update((doc) => {
      const existing = doc.repos.find((x) => x.key === rk)?.values ?? {};
      const next = change(existing);
      const rest = doc.repos.filter((x) => x.key !== rk);
      const repos = Object.keys(next).length === 0 ? rest : [...rest, { key: rk, values: next }];
      return ok({ ...doc, repos: repos.slice(-REPO_SETTINGS_CAP) });
    }, o);
    if (!r.ok) return r;
    if (r.value) {
      this.#refreshRepos();
      this.#emit({ scope: 'repo', keys: [key], repo });
    }
    return ok(undefined);
  }

  #emit(e: SettingsEvents['settings.changed']): void {
    if (this.#disposed) return;
    try {
      this.events.emit('settings.changed', e);
    } catch (error: unknown) {
      // A throwing listener is a defect in the listener; it must not break persistence.
      this.#log.error('settings listener threw', { error: String(error) });
    }
  }

  #refreshAll(): void {
    this.#refreshApp();
    this.#refreshRepos();
    this.#afterKeybindings(false);
    this.#afterThemes(false);
  }

  #refreshApp(): void {
    const v = validateValues(this.#app.value.values, 'app');
    // Unknown keys are normal after a downgrade; invalid values fall back to defaults.
    const invalidKeys = v.issues.filter((i) => i.reason !== 'unknown setting').map((i) => i.key);
    if (invalidKeys.length > 0)
      this.#log.warn('ignoring invalid saved settings', { keys: invalidKeys });
    this.#appValues = v.values;
  }

  #refreshRepos(): void {
    const map = new Map<string, SettingValues>();
    for (const r of this.#repos.value.repos) {
      const v = validateValues(r.values, 'repo');
      if (v.issues.length > 0) {
        this.#log.warn('ignoring invalid saved repository settings', {
          keys: v.issues.map((i) => i.key),
        });
      }
      map.set(r.key, v.values);
    }
    this.#repoValues = map;
  }

  #afterKeybindings(emit = true): void {
    this.#resolution = undefined;
    if (emit) this.#emit({ scope: 'keybindings', keys: [] });
  }

  #afterThemes(emit = true): void {
    const seen = new Set<string>();
    const out: CustomTheme[] = [];
    for (const raw of this.#themes.value.themes) {
      const p = customThemeSchema.safeParse(raw);
      if (!p.success || isBuiltinThemeId(p.data.id) || seen.has(p.data.id)) {
        this.#log.warn('ignoring invalid saved theme', { id: idOf(raw) });
        continue;
      }
      seen.add(p.data.id);
      out.push(p.data);
    }
    this.#customThemes = out;
    if (emit) this.#emit({ scope: 'themes', keys: [] });
  }

  #startWatching(): void {
    const onError = (scope: string, error: AppError | undefined): void => {
      if (error !== undefined)
        this.#log.warn('settings reload failed', { scope, code: error.code });
    };
    this.#app.watch((changed, error) => {
      onError('app', error);
      if (!changed) return;
      this.#refreshApp();
      this.#emit({ scope: 'app', keys: [] });
    });
    this.#repos.watch((changed, error) => {
      onError('repo', error);
      if (!changed) return;
      this.#refreshRepos();
      this.#emit({ scope: 'repo', keys: [] });
    });
    this.#keys.watch((changed, error) => {
      onError('keybindings', error);
      if (changed) this.#afterKeybindings();
    });
    this.#themes.watch((changed, error) => {
      onError('themes', error);
      if (changed) this.#afterThemes();
    });
  }
}

function idOf(raw: unknown): string | undefined {
  if (typeof raw !== 'object' || raw === null) return undefined;
  const id: unknown = Reflect.get(raw, 'id');
  return typeof id === 'string' ? id.slice(0, 64) : undefined;
}
