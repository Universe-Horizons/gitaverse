/**
 * `AvatarService` (F-008): author avatars. Initials always work offline; image providers
 * (Gravatar opt-in in Round 1, hosting providers later) are strategies tried in order.
 */
import { z } from 'zod';

import type { Identity } from '@git-averse/domain';
import {
  Lru,
  abortReason,
  err,
  ok,
  singleFlight,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type TimerSource,
} from '@git-averse/kernel';
import type { DocumentStorePort, HttpClientPort } from '@git-averse/ports';

import { sha256Hex } from './internal/sha256.js';

/** Number of avatar colours; `AvatarRef.color` is an index `0 .. avatarPaletteSize - 1`. */
export const avatarPaletteSize = 16;

/**
 * How to draw an author: initials on a colour, or an image (with the initials as the
 * placeholder while it loads and the fallback when it fails).
 */
export type AvatarRef =
  | { readonly kind: 'initials'; readonly initials: string; readonly color: number }
  | {
      readonly kind: 'image';
      readonly url: string;
      /** The {@link AvatarProvider.id} that supplied the image. */
      readonly provider: string;
      readonly initials: string;
      readonly color: number;
    };

/** What a provider may use. `http` is absent when the host gave the service no HTTP client. */
export interface AvatarProviderContext {
  readonly http: HttpClientPort | undefined;
  readonly store: DocumentStorePort;
}

/**
 * An avatar image source (Strategy). Providers must not contact the network unless the user
 * opted in to them.
 */
export interface AvatarProvider {
  readonly id: string;
  /**
   * The image URL for `identity`, or `null` when this provider has none.
   *
   * @returns Err for transient failures (the service falls back to the next provider);
   *   `Cancelled` from `o`.
   */
  resolve(
    identity: Identity,
    ctx: AvatarProviderContext,
    o?: CallOptions,
  ): AsyncResult<string | null>;
}

/** Remembered resolutions (per email and name) of one service. */
const resolvedMax = 2048;

/** What one shared resolution runs with: the identity and the first caller's options. */
interface ResolveArg {
  readonly identity: Identity;
  readonly options: CallOptions;
}

/**
 * Resolves avatars: each provider in order, then initials. Results are kept in memory
 * (bounded LRU) and concurrent requests for the same identity share one resolution.
 */
export class AvatarService {
  readonly #providers: readonly AvatarProvider[];
  readonly #ctx: AvatarProviderContext;
  readonly #logger: Logger | undefined;
  readonly #resolved = new Lru<string, AvatarRef>(resolvedMax);
  readonly #flight: (arg: ResolveArg, o?: CallOptions) => AsyncResult<AvatarRef>;

  constructor(
    providers: readonly AvatarProvider[],
    store: DocumentStorePort,
    http?: HttpClientPort,
    logger?: Logger,
  ) {
    this.#providers = providers.slice();
    this.#ctx = { http, store };
    this.#logger = logger;
    this.#flight = singleFlight(
      (arg, signal) => this.#resolve(arg.identity, { ...arg.options, signal }),
      (arg) => identityKey(arg.identity),
    );
  }

  /**
   * The avatar of `identity`. Never fails because of a provider: a provider error falls back to
   * the next provider and finally to initials. Providers run with `o`'s `priority` (default
   * `'background'`) and `timeoutMs`; concurrent calls for one identity share the first caller's.
   *
   * @returns Err only with `Cancelled`/`Timeout` from `o`.
   */
  async resolve(identity: Identity, o?: CallOptions): AsyncResult<AvatarRef> {
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const key = identityKey(identity);
    const hit = this.#resolved.get(key);
    if (hit !== undefined) return ok(hit);
    const { signal, ...options } = o ?? {};
    return this.#flight(
      { identity, options: { priority: 'background', ...options } },
      signal === undefined ? {} : { signal },
    );
  }

  /** Forgets remembered resolutions (e.g. after the user toggled Gravatar). */
  clear(): void {
    this.#resolved.clear();
  }

  async #resolve(
    identity: Identity,
    o: CallOptions & { readonly signal: AbortSignal },
  ): AsyncResult<AvatarRef> {
    const initials = initialsOf(identity);
    const color = avatarColor(identity);
    for (const provider of this.#providers) {
      const r = await provider.resolve(identity, this.#ctx, o);
      if (o.signal.aborted) return err(abortReason(o.signal));
      if (!r.ok) {
        this.#logger?.debug('avatar provider failed', {
          provider: provider.id,
          code: r.error.code,
        });
        continue;
      }
      if (r.value !== null) {
        const ref: AvatarRef = {
          kind: 'image',
          url: r.value,
          provider: provider.id,
          initials,
          color,
        };
        this.#resolved.set(identityKey(identity), ref);
        return ok(ref);
      }
    }
    const ref: AvatarRef = { kind: 'initials', initials, color };
    this.#resolved.set(identityKey(identity), ref);
    return ok(ref);
  }
}

function normalizedEmail(identity: Identity): string {
  return identity.email.trim().toLowerCase();
}

function identityKey(identity: Identity): string {
  return `${normalizedEmail(identity)}\0${identity.name.trim()}`;
}

const letterOrDigit = /[\p{L}\p{N}]/u;

function firstLetter(word: string): string | undefined {
  for (const ch of word) if (letterOrDigit.test(ch)) return ch;
  return undefined;
}

/**
 * Up to two initials: the first letters of the first and last words of the name (`Ada
 * Lovelace` → `AL`, `josé` → `J`), else the first letter of the email's local part, else `?`.
 * Unicode-aware (letters outside ASCII and astral characters are kept whole).
 */
export function initialsOf(identity: Identity): string {
  const words = identity.name
    .trim()
    .split(/\s+/u)
    .map(firstLetter)
    .filter((c): c is string => c !== undefined);
  const first = words[0];
  if (first !== undefined) {
    const last = words.length > 1 ? words[words.length - 1] : undefined;
    return (first + (last ?? '')).toUpperCase();
  }
  const local = identity.email.trim().split('@')[0] ?? '';
  const fromEmail = firstLetter(local);
  return fromEmail === undefined ? '?' : fromEmail.toUpperCase();
}

/** A stable colour index for the identity (FNV-1a of the normalised email, else the name). */
export function avatarColor(identity: Identity): number {
  const basis = normalizedEmail(identity) === '' ? identity.name.trim() : normalizedEmail(identity);
  let hash = 0x811c9dc5;
  for (let i = 0; i < basis.length; i++) {
    hash ^= basis.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash % avatarPaletteSize;
}

/** Options of {@link GravatarProvider}. */
export interface GravatarOptions {
  /** The user's opt-in, read on every resolution (Gravatar is off by default, privacy). */
  readonly enabled: () => boolean;
  /** Image size in pixels (default 64). */
  readonly size?: number;
  /** Enables expiry of remembered answers (`ttlMs`); without a clock they never expire. */
  readonly clock?: TimerSource;
  /** How long a remembered answer is trusted (default 7 days). */
  readonly ttlMs?: number;
}

const gravatarCacheSchema = z.object({
  v: z.literal(1),
  exists: z.boolean(),
  at: z.number(),
});

const defaultTtlMs = 7 * 24 * 60 * 60 * 1000;

/**
 * Gravatar (opt-in): the image at `https://gravatar.com/avatar/<sha256(email)>`. Existence is
 * checked once with a `HEAD` request (`d=404`) and remembered in the document store
 * (`avatars/gravatar/<hash>`), so known authors cost no request. Nothing is requested while
 * `enabled()` is false or no HTTP client is available.
 */
export class GravatarProvider implements AvatarProvider {
  readonly id = 'gravatar';
  readonly #enabled: () => boolean;
  readonly #size: number;
  readonly #clock: TimerSource | undefined;
  readonly #ttlMs: number;

  constructor(opts: GravatarOptions) {
    this.#enabled = opts.enabled;
    this.#size = Math.min(2048, Math.max(1, Math.floor(opts.size ?? 64)));
    this.#clock = opts.clock;
    this.#ttlMs = opts.ttlMs ?? defaultTtlMs;
  }

  /** The image URL Gravatar serves for `email` (no request is made). */
  urlFor(email: string): string {
    const hash = sha256Hex(email.trim().toLowerCase());
    return `https://gravatar.com/avatar/${hash}?s=${String(this.#size)}&d=404`;
  }

  async resolve(
    identity: Identity,
    ctx: AvatarProviderContext,
    o?: CallOptions,
  ): AsyncResult<string | null> {
    const email = identity.email.trim().toLowerCase();
    if (!this.#enabled() || ctx.http === undefined || email === '' || !email.includes('@')) {
      return ok(null);
    }
    const hash = sha256Hex(email);
    const url = this.urlFor(email);
    const name = `avatars/gravatar/${hash}`;
    const stored = await ctx.store.read(name, o);
    let version: number | null = null;
    if (stored.ok && stored.value !== null) {
      version = stored.value.version;
      const parsed = gravatarCacheSchema.safeParse(stored.value.doc);
      if (parsed.success && this.#fresh(parsed.data.at)) {
        return ok(parsed.data.exists ? url : null);
      }
    }
    const response = await ctx.http.request(
      { method: 'HEAD', url, followRedirects: true, maxResponseBytes: 0 },
      o,
    );
    if (!response.ok) return response;
    const status = response.value.status;
    if (status !== 200 && status !== 404) return ok(null);
    const exists = status === 200;
    const at = this.#clock?.now() ?? 0;
    // Best effort: a concurrent writer (Stale) or a store failure only costs a later request.
    await ctx.store.write(name, { v: 1, exists, at }, version, o);
    return ok(exists ? url : null);
  }

  #fresh(at: number): boolean {
    if (this.#clock === undefined) return true;
    return this.#clock.now() - at < this.#ttlMs;
  }
}
