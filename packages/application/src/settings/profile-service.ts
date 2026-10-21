/**
 * `ProfileService`: multiple profiles with their own identity, integrations, preferences, tabs
 * and avatar; switching restores the profile's tabs and optionally syncs the identity to the
 * global git config (F-141). Switching is all-or-nothing: every step is compensated on failure.
 */
import { z } from 'zod';

import {
  EventBus,
  err,
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort } from '@git-averse/ports';

import type { OpenTab } from '../appstate/index.js';

import {
  applyIdentity,
  restoreIdentity,
  type GlobalGitConfig,
  type IdentityMemento,
} from './global-git-config.js';
import { DocumentSlot } from './internal/doc-slot.js';
import { abortedError, fail, invalid } from './internal/errors.js';
import {
  DEFAULT_PROFILE_ID,
  MAX_PROFILES,
  PROFILES_SCHEMA_VERSION,
  profileAvatarSchema,
  profileIdentitySchema,
  profileIntegrationSchema,
  profilesDocumentSchema,
  type NewProfile,
  type Profile,
  type ProfilePatch,
  type ProfilesDocument,
} from './profiles.js';
import { validateValuesStrict } from './settings-model.js';
import type { SettingsService } from './settings-service.js';

/** The open-tabs store `ProfileService` swaps on switch (satisfied by `AppStateService.tabs`). */
export interface TabsStore {
  list(): readonly OpenTab[];
  set(tabs: readonly OpenTab[], o?: CallOptions): AsyncResult<void>;
}

/** Dependencies of {@link ProfileService}. */
export interface ProfileServiceDeps {
  readonly store: DocumentStorePort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly tabs: TabsStore;
  /** Receives the active profile's preferences as the `profile` settings layer. */
  readonly settings?: SettingsService;
  /** Where the identity is synced for profiles with `gitconfigSync`. */
  readonly gitConfig?: GlobalGitConfig;
}

/** Events of {@link ProfileService}. */
export interface ProfileEvents {
  'profile.changed': {
    readonly kind: 'created' | 'updated' | 'switched' | 'removed' | 'reloaded';
    readonly id: string;
  };
}

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

const emptyDoc = (): ProfilesDocument => ({
  schemaVersion: PROFILES_SCHEMA_VERSION,
  activeId: '',
  profiles: [],
});

const nameKey = (name: string): string => name.trim().toLowerCase();

/**
 * Profiles over a `DocumentStorePort`. The first {@link load} creates the `default` profile
 * from the current tabs when none exists.
 */
export class ProfileService {
  /** `profile.changed` fires after every change, local or external. */
  readonly events = new EventBus<ProfileEvents>();

  readonly #slot: DocumentSlot<ProfilesDocument>;
  readonly #clock: ClockPort;
  readonly #log: Logger;
  readonly #tabs: TabsStore;
  readonly #settings: SettingsService | undefined;
  readonly #git: GlobalGitConfig | undefined;
  #counter = 0;
  #disposed = false;
  /** Serialises compound operations (switch touches three stores). */
  #queue: Promise<unknown> = Promise.resolve();

  constructor(deps: ProfileServiceDeps) {
    this.#clock = deps.clock;
    this.#log = deps.logger.child({ module: 'profiles' });
    this.#tabs = deps.tabs;
    this.#settings = deps.settings;
    this.#git = deps.gitConfig;
    this.#slot = new DocumentSlot({
      store: deps.store,
      clock: deps.clock,
      logger: deps.logger,
      name: 'settings/profiles',
      label: 'profiles',
      // The schema parses exactly ProfilesDocument; zod's readonly wrapper only changes the nominal type.
      schema: profilesDocumentSchema as z.ZodType<ProfilesDocument, z.ZodTypeDef, unknown>,
      empty: emptyDoc,
      currentVersion: PROFILES_SCHEMA_VERSION,
    });
  }

  /**
   * Loads the profiles, creating the default one when there is none, and applies the active
   * profile's preferences as the settings layer.
   *
   * @returns Err `Io`, `Cancelled`, or `ParseError` / `Unsupported` for an unusable document
   * (in-memory defaults are used and nothing is overwritten for `Unsupported`).
   */
  async load(o?: CallOptions): AsyncResult<void> {
    const loaded = await this.#slot.load(o);
    let problem: AppError | undefined;
    if (!loaded.ok) {
      if (loaded.error.code !== 'ParseError' && loaded.error.code !== 'Unsupported') return loaded;
      problem = loaded.error;
    }
    if (this.#slot.value.profiles.length === 0) {
      const created = await this.#slot.update((doc) => {
        if (doc.profiles.length > 0) return ok(doc);
        const now = this.#clock.now();
        return ok({
          ...doc,
          activeId: DEFAULT_PROFILE_ID,
          profiles: [
            {
              id: DEFAULT_PROFILE_ID,
              name: 'Default',
              identity: {},
              avatar: { kind: 'initials' as const },
              integrations: [],
              preferences: {},
              tabs: [],
              gitconfigSync: false,
              createdAt: now,
              updatedAt: now,
            },
          ],
        });
      }, o);
      if (!created.ok) return problem === undefined ? created : err(problem);
    }
    this.#applyLayer();
    this.#slot.watch((changed) => {
      if (!changed || this.#disposed) return;
      this.#applyLayer();
      this.#emit('reloaded', this.#slot.value.activeId);
    });
    return problem === undefined ? ok(undefined) : err(problem);
  }

  /** Stops watching and drops listeners. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    this.#slot.dispose();
    this.events.clear();
  }

  /** All profiles in creation order. */
  list(): readonly Profile[] {
    return this.#slot.value.profiles;
  }

  /** The active profile (the default one exists after {@link load}). */
  active(): Profile | undefined {
    return this.get(this.#slot.value.activeId);
  }

  get(id: string): Profile | undefined {
    return this.#slot.value.profiles.find((p) => p.id === id);
  }

  /**
   * Creates a profile (it does not become active). The id is derived from the name.
   *
   * @returns the profile; Err `InvalidArgument` for an invalid or duplicate name, invalid
   * identity, integrations or preferences, a sync without name and email, or more than
   * {@link MAX_PROFILES} profiles.
   */
  create(input: NewProfile, o?: CallOptions): AsyncResult<Profile> {
    return this.#serial(async () => {
      const checked = this.#check(input, undefined);
      if (!checked.ok) return checked;
      let created: Profile | undefined;
      const r = await this.#slot.update((doc) => {
        if (doc.profiles.length >= MAX_PROFILES) {
          return err(
            invalid('too-many-profiles', 'At most {max} profiles are supported.', {
              max: MAX_PROFILES,
            }),
          );
        }
        if (doc.profiles.some((p) => nameKey(p.name) === nameKey(checked.value.name))) {
          return err(
            invalid('duplicate-profile', 'A profile named "{name}" already exists.', {
              name: checked.value.name,
            }),
          );
        }
        const now = this.#clock.now();
        created = {
          id: this.#newId(checked.value.name, doc),
          ...checked.value,
          tabs: [],
          createdAt: now,
          updatedAt: now,
        };
        return ok({
          ...doc,
          activeId: doc.activeId === '' ? created.id : doc.activeId,
          profiles: [...doc.profiles, created],
        });
      }, o);
      if (!r.ok) return r;
      if (created === undefined) return err(invalid('profile', 'The profile was not created.'));
      this.#emit('created', created.id);
      return ok(created);
    });
  }

  /**
   * Changes a profile. For the active profile the new preferences apply at once and, with
   * `gitconfigSync`, the identity is written to the global git config (undone when saving fails).
   *
   * @returns the updated profile; Err `NotFound` for an unknown id, `InvalidArgument` as for
   * {@link create}.
   */
  update(id: string, patch: ProfilePatch, o?: CallOptions): AsyncResult<Profile> {
    return this.#serial(async () => {
      const current = this.get(id);
      if (current === undefined) return err(notFound(id));
      const checked = this.#check({ ...profileToInput(current), ...patch }, current);
      if (!checked.ok) return checked;
      const isActive = this.#slot.value.activeId === id;
      let memento: IdentityMemento | undefined;
      if (isActive && checked.value.gitconfigSync) {
        const synced = await this.#sync(checked.value, o);
        if (!synced.ok) return synced;
        memento = synced.value;
      }
      let updated: Profile | undefined;
      const r = await this.#slot.update((doc) => {
        const existing = doc.profiles.find((p) => p.id === id);
        if (existing === undefined) return err(notFound(id));
        if (
          doc.profiles.some((p) => p.id !== id && nameKey(p.name) === nameKey(checked.value.name))
        ) {
          return err(
            invalid('duplicate-profile', 'A profile named "{name}" already exists.', {
              name: checked.value.name,
            }),
          );
        }
        updated = { ...existing, ...checked.value, updatedAt: this.#clock.now() };
        const next = updated;
        return ok({ ...doc, profiles: doc.profiles.map((p) => (p.id === id ? next : p)) });
      }, o);
      if (!r.ok) {
        await this.#undoSync(memento);
        return r;
      }
      if (updated === undefined) return err(notFound(id));
      if (isActive) this.#applyLayer();
      this.#emit('updated', id);
      return ok(updated);
    });
  }

  /**
   * Switches the active profile: saves the current tabs into the profile being left, syncs the
   * target's identity when it has `gitconfigSync`, replaces the open tabs with the target's and
   * applies its preferences. If any step fails, the earlier ones are undone and the original
   * error is returned. Switching to the active profile is a no-op.
   *
   * @returns Err `NotFound`, `Cancelled` (only before the first change), or the failing step's error.
   */
  switch(id: string, o?: CallOptions): AsyncResult<Profile> {
    return this.#serial(async () => {
      const target = this.get(id);
      if (target === undefined) return err(notFound(id));
      const outgoingId = this.#slot.value.activeId;
      if (outgoingId === id) return ok(target);
      const cancelled = abortedError(o);
      if (cancelled !== undefined) return err(cancelled);

      let memento: IdentityMemento | undefined;
      if (target.gitconfigSync) {
        const synced = await this.#sync(target, o);
        if (!synced.ok) return synced;
        memento = synced.value;
      }

      const savedTabs = this.#tabs.list();
      const previousDoc = this.#slot.value;
      const saved = await this.#slot.update((doc) => {
        if (!doc.profiles.some((p) => p.id === id)) return err(notFound(id));
        const now = this.#clock.now();
        return ok({
          ...doc,
          activeId: id,
          profiles: doc.profiles.map((p) =>
            p.id === doc.activeId ? { ...p, tabs: savedTabs, updatedAt: now } : p,
          ),
        });
      }, o);
      if (!saved.ok) {
        await this.#undoSync(memento);
        return saved;
      }

      // From here on the compensation must run even if the caller cancels.
      const applied = await this.#tabs.set(target.tabs, o);
      if (!applied.ok) {
        const rolledBack = await this.#slot.update(() => ok(previousDoc));
        if (!rolledBack.ok) {
          this.#log.error('profile switch rollback failed', { code: rolledBack.error.code });
        }
        await this.#undoSync(memento);
        return applied;
      }
      this.#applyLayer();
      this.#emit('switched', id);
      return ok(this.get(id) ?? target);
    });
  }

  /**
   * Removes a profile. The active profile and the last remaining profile cannot be removed.
   *
   * @returns Err `NotFound`, or `PreconditionFailed` for the active profile.
   */
  remove(id: string, o?: CallOptions): AsyncResult<void> {
    return this.#serial(async () => {
      if (this.get(id) === undefined) return err(notFound(id));
      if (this.#slot.value.activeId === id) {
        return err(
          invalid(
            'profile-active',
            'The active profile cannot be removed; switch to another one first.',
          ),
        );
      }
      const r = await this.#slot.update(
        (doc) => ok({ ...doc, profiles: doc.profiles.filter((p) => p.id !== id) }),
        o,
      );
      if (!r.ok) return r;
      this.#emit('removed', id);
      return ok(undefined);
    });
  }

  /** Validates and normalises a profile description (id and timestamps excluded). */
  #check(
    input: NewProfile,
    existing: Profile | undefined,
  ): Result<Omit<Mutable<Profile>, 'id' | 'tabs' | 'createdAt' | 'updatedAt'>> {
    const name = input.name.trim();
    if (name === '' || name.length > 100) {
      return err(invalid('profile-name', 'A profile needs a name of 1 to 100 characters.'));
    }
    const identity = profileIdentitySchema.safeParse(input.identity ?? existing?.identity ?? {});
    const avatar = profileAvatarSchema.safeParse(
      input.avatar ?? existing?.avatar ?? { kind: 'initials' },
    );
    const integrations = z
      .array(profileIntegrationSchema)
      .max(50)
      .safeParse(input.integrations ?? existing?.integrations ?? []);
    for (const [what, r] of [
      ['identity', identity],
      ['avatar', avatar],
      ['integrations', integrations],
    ] as const) {
      if (!r.success) {
        return err(
          invalid('profile-field', 'The profile {what} is not valid: {reason}', {
            what,
            reason: r.error.issues[0]?.message ?? 'invalid',
          }),
        );
      }
    }
    if (!identity.success || !avatar.success || !integrations.success) {
      return err(invalid('profile-field', 'The profile is not valid.'));
    }
    const keys = new Set(integrations.data.map((i) => `${i.provider}\u0000${i.accountId}`));
    if (keys.size !== integrations.data.length) {
      return err(
        invalid('profile-field', 'The profile {what} is not valid: {reason}', {
          what: 'integrations',
          reason: 'duplicate account',
        }),
      );
    }
    const preferences = validateValuesStrict(
      input.preferences ?? existing?.preferences ?? {},
      'profile',
    );
    if (!preferences.ok) return preferences;
    const gitconfigSync = input.gitconfigSync ?? existing?.gitconfigSync ?? false;
    if (gitconfigSync && (identity.data.name === undefined || identity.data.email === undefined)) {
      return err(invalid('identity', 'A synced identity needs a name and an email.'));
    }
    if (gitconfigSync && this.#git === undefined) {
      return err(invalid('sync-unavailable', 'The git config sync is not available.'));
    }
    return ok({
      name,
      identity: identity.data,
      avatar: avatar.data,
      integrations: integrations.data,
      preferences: { ...preferences.value },
      gitconfigSync,
    });
  }

  async #sync(
    p: Pick<Profile, 'identity'>,
    o?: CallOptions,
  ): AsyncResult<IdentityMemento | undefined> {
    const git = this.#git;
    const { name, email, signingKey } = p.identity;
    if (git === undefined || name === undefined || email === undefined) return ok(undefined);
    return applyIdentity(git, { name, email, signingKey }, o);
  }

  async #undoSync(memento: IdentityMemento | undefined): Promise<void> {
    if (memento === undefined || this.#git === undefined) return;
    const r = await restoreIdentity(this.#git, memento);
    if (!r.ok) this.#log.error('git config identity rollback failed', { code: r.error.code });
  }

  #applyLayer(): void {
    const v = validateValuesStrict(this.active()?.preferences ?? {}, 'profile');
    // Stored preferences were validated on write; a hand-edited document falls back to the lenient path.
    this.#settings?.setProfileLayer(v.ok ? v.value : (this.active()?.preferences ?? {}));
  }

  #emit(kind: ProfileEvents['profile.changed']['kind'], id: string): void {
    if (this.#disposed) return;
    try {
      this.events.emit('profile.changed', { kind, id });
    } catch (e: unknown) {
      this.#log.error('profile listener threw', { error: String(e) });
    }
  }

  /** `<slug of the name>`, made unique with a numeric suffix. */
  #newId(name: string, doc: ProfilesDocument): string {
    const slug =
      name
        .toLowerCase()
        .normalize('NFKD')
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-+|-+$/g, '')
        .slice(0, 40) || 'profile';
    const taken = new Set(doc.profiles.map((p) => p.id));
    let id = slug;
    while (taken.has(id)) {
      this.#counter++;
      id = `${slug}-${String(this.#counter)}`;
    }
    return id;
  }

  #serial<T>(fn: () => AsyncResult<T>): AsyncResult<T> {
    const run = this.#queue.then(fn);
    this.#queue = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }
}

function notFound(id: string): AppError {
  return fail('NotFound', 'profile-not-found', 'There is no profile "{id}".', {
    id: id.slice(0, 100),
  });
}

function profileToInput(p: Profile): NewProfile {
  return {
    name: p.name,
    identity: p.identity,
    avatar: p.avatar,
    integrations: p.integrations,
    preferences: p.preferences,
    gitconfigSync: p.gitconfigSync,
  };
}
