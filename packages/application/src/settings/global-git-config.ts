/**
 * Access to the user's global git configuration, for the optional profile sync (F-141).
 * The port is deliberately tiny so tests can use a fake and hosts can adapt `ConfigPort`.
 */
import type { RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { ConfigPort } from '@git-averse/ports';

import { invalid } from './internal/errors.js';

/** Read and write `--global` git config values. Keys are `section.name`. */
export interface GlobalGitConfig {
  /** @returns the value, or `null` when unset. */
  get(key: string, o?: CallOptions): AsyncResult<string | null>;
  set(key: string, value: string, o?: CallOptions): AsyncResult<void>;
  /** Succeeds when the key was not set. */
  unset(key: string, o?: CallOptions): AsyncResult<void>;
}

/**
 * Adapts a `ConfigPort` to {@link GlobalGitConfig}. `ConfigPort.set` needs a repository to run
 * git in, so `anchor` is any open repository: the `global` scope is written regardless of it.
 */
export function globalGitConfigFromPort(
  config: ConfigPort,
  anchor: RepositoryInfo,
): GlobalGitConfig {
  return {
    async get(key, o) {
      const entries = await config.list(null, o);
      if (!entries.ok) return entries;
      let value: string | null = null;
      for (const e of entries.value) {
        if (e.scope === 'global' && e.key.toLowerCase() === key.toLowerCase()) value = e.value;
      }
      return ok(value);
    },
    set(key, value, o) {
      return config.set(anchor, key, value, 'global', o);
    },
    unset(key, o) {
      return config.unset(anchor, key, 'global', o);
    },
  };
}

/** The git keys written by the identity sync. */
export const identityConfigKeys = ['user.name', 'user.email', 'user.signingkey'] as const;
export type IdentityConfigKey = (typeof identityConfigKeys)[number];

/** Previous values of the identity keys (Memento): `null` means the key was unset. */
export type IdentityMemento = Readonly<Record<IdentityConfigKey, string | null>>;

/** The identity a profile syncs. */
export interface SyncedIdentity {
  readonly name: string;
  readonly email: string;
  readonly signingKey?: string | undefined;
}

/**
 * Writes `identity` to the global config: `user.name` and `user.email` are set, `user.signingkey`
 * is set or removed. All three previous values are captured first so a failure part-way (or a
 * later step of the caller) can be undone with {@link restoreIdentity}.
 *
 * @returns the memento of the previous values; Err from the config port (the config is then
 * restored to its previous state, best effort).
 */
export async function applyIdentity(
  git: GlobalGitConfig,
  identity: SyncedIdentity,
  o?: CallOptions,
): AsyncResult<IdentityMemento> {
  const previous: Record<IdentityConfigKey, string | null> = {
    'user.name': null,
    'user.email': null,
    'user.signingkey': null,
  };
  for (const key of identityConfigKeys) {
    const r = await git.get(key, o);
    if (!r.ok) return r;
    previous[key] = r.value;
  }
  if (identity.name === '' || identity.email === '') {
    return err(invalid('identity', 'A synced identity needs a name and an email.'));
  }
  const memento: IdentityMemento = previous;
  const wanted: readonly (readonly [IdentityConfigKey, string | undefined])[] = [
    ['user.name', identity.name],
    ['user.email', identity.email],
    ['user.signingkey', identity.signingKey],
  ];
  for (const [key, value] of wanted) {
    if (previous[key] === (value ?? null)) continue;
    const r = value === undefined ? await git.unset(key, o) : await git.set(key, value, o);
    if (!r.ok) {
      await restoreIdentity(git, memento);
      return r;
    }
  }
  return ok(memento);
}

/** Puts the identity keys back to `memento` (never cancelled; keeps going after a failure). */
export async function restoreIdentity(
  git: GlobalGitConfig,
  memento: IdentityMemento,
): AsyncResult<void> {
  let first: Awaited<AsyncResult<void>> | undefined;
  for (const key of identityConfigKeys) {
    const value = memento[key];
    const current = await git.get(key);
    if (current.ok && current.value === value) continue;
    const r = value === null ? await git.unset(key) : await git.set(key, value);
    if (!r.ok) first ??= r;
  }
  return first ?? ok(undefined);
}
