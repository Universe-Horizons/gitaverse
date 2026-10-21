/**
 * Profile model (F-141): identity, integrations, preferences, tabs and avatar per profile.
 * Profiles never contain credentials: integrations reference accounts by id only.
 */
import { z } from 'zod';

import { openTabSchema } from '../appstate/index.js';

import { hasControlChars } from './internal/errors.js';

/** Schema version of the profiles document. */
export const PROFILES_SCHEMA_VERSION = 1;
/** Maximum number of profiles. */
export const MAX_PROFILES = 50;
/** The id of the profile created on first run. */
export const DEFAULT_PROFILE_ID = 'default';

const noControl = (s: string): boolean => !hasControlChars(s);

/** Git identity of a profile. */
export const profileIdentitySchema = z
  .object({
    name: z
      .string()
      .min(1)
      .max(200)
      .refine(noControl, 'control characters are not allowed')
      .optional(),
    email: z
      .string()
      .min(3)
      .max(320)
      .refine(noControl, 'control characters are not allowed')
      .refine((s) => !/\s/.test(s) && s.includes('@'), 'not an email address')
      .optional(),
    signingKey: z
      .string()
      .min(1)
      .max(512)
      .refine(noControl, 'control characters are not allowed')
      .optional(),
  })
  .strict()
  .readonly();
export type ProfileIdentity = z.infer<typeof profileIdentitySchema>;

/** A connected account reference (provider and account id; never a token). */
export const profileIntegrationSchema = z
  .object({
    provider: z.string().regex(/^[a-z0-9][a-z0-9-]{0,63}$/, 'invalid provider id'),
    accountId: z.string().min(1).max(256).refine(noControl, 'control characters are not allowed'),
  })
  .strict()
  .readonly();
export type ProfileIntegration = z.infer<typeof profileIntegrationSchema>;

/** The avatar of a profile. */
export const profileAvatarSchema = z
  .discriminatedUnion('kind', [
    z.object({ kind: z.literal('initials') }).strict(),
    z
      .object({
        kind: z.literal('url'),
        url: z
          .string()
          .max(2048)
          .regex(/^https?:\/\/\S+$/i, 'not an http(s) URL')
          .refine(noControl, 'control characters are not allowed'),
      })
      .strict(),
    z
      .object({
        kind: z.literal('file'),
        path: z.string().min(1).max(4096).refine(noControl, 'invalid path'),
      })
      .strict(),
  ])
  .readonly();
export type ProfileAvatar = z.infer<typeof profileAvatarSchema>;

/** A stored profile. */
export const profileSchema = z
  .object({
    id: z.string().regex(/^[a-z0-9][a-z0-9-]{0,62}$/, 'invalid profile id'),
    name: z.string().min(1).max(100).refine(noControl, 'control characters are not allowed'),
    identity: profileIdentitySchema,
    avatar: profileAvatarSchema,
    integrations: z.array(profileIntegrationSchema).max(50).readonly(),
    /** Sparse setting overrides (profile-eligible keys only; validated by the settings catalogue). */
    preferences: z.record(z.unknown()),
    /** Tabs saved when the profile was left; restored when it is switched to. */
    tabs: z.array(openTabSchema).max(100).readonly(),
    /** Write the identity to the global git config while this profile is active. */
    gitconfigSync: z.boolean(),
    createdAt: z.number().int().nonnegative(),
    updatedAt: z.number().int().nonnegative(),
  })
  .strict()
  .readonly();
export type Profile = z.infer<typeof profileSchema>;

/** The stored profiles document. */
export const profilesDocumentSchema = z
  .object({
    schemaVersion: z.number().int().min(1),
    activeId: z.string(),
    profiles: z.array(profileSchema).max(MAX_PROFILES),
  })
  .strict()
  .readonly()
  .superRefine((d, ctx) => {
    const ids = new Set(d.profiles.map((p) => p.id));
    if (ids.size !== d.profiles.length)
      ctx.addIssue({ code: 'custom', message: 'duplicate profile id' });
    if (d.profiles.length > 0 && !ids.has(d.activeId)) {
      ctx.addIssue({ code: 'custom', message: 'the active profile does not exist' });
    }
  });
export type ProfilesDocument = z.infer<typeof profilesDocumentSchema>;

/** What `ProfileService.create` takes. */
export interface NewProfile {
  readonly name: string;
  readonly identity?: ProfileIdentity;
  readonly avatar?: ProfileAvatar;
  readonly integrations?: readonly ProfileIntegration[];
  readonly preferences?: Readonly<Record<string, unknown>>;
  readonly gitconfigSync?: boolean;
}

/** What `ProfileService.update` may change (tabs are managed by switching). */
export type ProfilePatch = Partial<NewProfile>;

/**
 * Builder of {@link NewProfile} (Builder pattern):
 * `new ProfileBuilder('Work').identity({ name, email }).integration('github', 'acct-1').build()`.
 */
export class ProfileBuilder {
  #name: string;
  #identity: ProfileIdentity | undefined;
  #avatar: ProfileAvatar | undefined;
  readonly #integrations: ProfileIntegration[] = [];
  #preferences: Record<string, unknown> = {};
  #sync: boolean | undefined;

  constructor(name: string) {
    this.#name = name;
  }

  name(name: string): this {
    this.#name = name;
    return this;
  }

  identity(identity: ProfileIdentity): this {
    this.#identity = identity;
    return this;
  }

  avatar(avatar: ProfileAvatar): this {
    this.#avatar = avatar;
    return this;
  }

  /** Adds a connected account reference. */
  integration(provider: string, accountId: string): this {
    this.#integrations.push({ provider, accountId });
    return this;
  }

  /** Sets one preference (a profile-eligible setting key). */
  preference(key: string, value: unknown): this {
    this.#preferences = { ...this.#preferences, [key]: value };
    return this;
  }

  /** Enables or disables the global git config sync. */
  syncGitConfig(enabled: boolean): this {
    this.#sync = enabled;
    return this;
  }

  /** The plain description; it is validated by `ProfileService.create`. */
  build(): NewProfile {
    return {
      name: this.#name,
      ...(this.#identity === undefined ? {} : { identity: this.#identity }),
      ...(this.#avatar === undefined ? {} : { avatar: this.#avatar }),
      integrations: [...this.#integrations],
      preferences: { ...this.#preferences },
      ...(this.#sync === undefined ? {} : { gitconfigSync: this.#sync }),
    };
  }
}
