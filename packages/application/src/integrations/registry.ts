/**
 * `ProviderRegistry` (plug-in registry + factory): hosting provider factories register here;
 * the registry turns a remote URL plus the user's accounts into a ready connection, cached per
 * account and wrapped in a per-host circuit breaker.
 */
import {
  EventBus,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Secret,
} from '@git-averse/kernel';
import type { ClockPort, HttpClientPort } from '@git-averse/ports';

import {
  CircuitBreaker,
  withCircuitBreaker,
  type CircuitBreakerOptions,
  type CircuitEvents,
} from './circuit-breaker.js';
import { hostName, normalizeHost, sameText } from './internal/support.js';
import type {
  HostedRepoId,
  HostingProviderPort,
  ProviderContext,
  ProviderFactory,
} from './ports.js';
import { genericRepoId, parseRemoteUrl } from './remote-url.js';

/** A connected hosting account. Never holds the token (that lives in the credential store). */
export interface HostingAccount {
  /** `providerId:host:login` (stable, lower case). */
  readonly id: string;
  readonly providerId: string;
  /** Lower-case host, default port removed. */
  readonly host: string;
  /** API/web base URL of a self-hosted instance. */
  readonly baseUrl?: string;
  readonly login: string;
  readonly displayName?: string;
  readonly avatarUrl?: string;
  readonly auth: 'oauth' | 'pat';
  readonly scopes: readonly string[];
  /**
   * Owners (users, organisations, groups) this account is preferred for; empty: no
   * preference (F-111).
   */
  readonly owners: readonly string[];
  /** The account used for its host when no owner rule decides. */
  readonly isDefault: boolean;
  /** Milliseconds since the epoch. */
  readonly addedAt: number;
}

/** What {@link ProviderRegistry.resolve} found for a remote URL. */
export interface ProviderResolution {
  readonly factory: ProviderFactory;
  /** `null`: no account matched; the connection is anonymous (public data only). */
  readonly account: HostingAccount | null;
  readonly repo: HostedRepoId;
  readonly provider: HostingProviderPort;
}

/** Dependencies of {@link ProviderRegistry}. */
export interface ProviderRegistryDeps {
  readonly http: HttpClientPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** The token of an account (`AccountService.token`). */
  readonly token: (account: HostingAccount, o?: CallOptions) => AsyncResult<Secret | null>;
  readonly breaker?: CircuitBreakerOptions;
}

/** Events of the registry. */
export interface ProviderRegistryEvents extends CircuitEvents {
  'provider.registered': { readonly id: string };
  'provider.unregistered': { readonly id: string };
}

function ownerMatches(owners: readonly string[], owner: string): boolean {
  const o = owner.toLowerCase();
  return owners.some((x) => {
    const want = x.toLowerCase();
    return o === want || o.startsWith(`${want}/`);
  });
}

function sameHost(a: string, b: string): boolean {
  const na = normalizeHost(a);
  const nb = normalizeHost(b);
  return na === nb || hostName(na) === hostName(nb);
}

/**
 * Picks the account for `repo` among `accounts` (F-111): only accounts on the repository's host
 * (and of `providerId` when given) qualify; then, in order, an account whose `owners` list the
 * repository owner (or a parent group of it), one whose login is the owner, the host's default
 * account, an account without owner preferences, and finally the earliest added.
 */
export function matchAccount(
  accounts: readonly HostingAccount[],
  repo: Pick<HostedRepoId, 'host' | 'owner'>,
  providerId?: string,
): HostingAccount | undefined {
  let best: HostingAccount | undefined;
  let bestScore: readonly number[] = [];
  for (const a of accounts) {
    if (!sameHost(a.host, repo.host)) continue;
    if (providerId !== undefined && a.providerId !== providerId) continue;
    const score = [
      ownerMatches(a.owners, repo.owner) ? 1 : 0,
      sameText(a.login, repo.owner) ? 1 : 0,
      a.isDefault ? 1 : 0,
      a.owners.length === 0 ? 1 : 0,
      -a.addedAt,
    ];
    if (best === undefined || compareScores(score, bestScore) > 0) {
      best = a;
      bestScore = score;
    }
  }
  return best;
}

function compareScores(a: readonly number[], b: readonly number[]): number {
  for (let i = 0; i < a.length; i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
}

/** Hosting provider plug-in registry. */
export class ProviderRegistry {
  readonly events = new EventBus<ProviderRegistryEvents>();
  readonly #deps: ProviderRegistryDeps;
  readonly #factories = new Map<string, ProviderFactory>();
  readonly #connections = new Map<string, { factory: string; port: HostingProviderPort }>();
  readonly #breakers = new Map<string, CircuitBreaker>();

  constructor(deps: ProviderRegistryDeps) {
    this.#deps = deps;
  }

  /**
   * Registers a factory. Releasing unregisters it and drops its cached connections.
   *
   * @throws Error when a factory with the same id is registered (a wiring defect).
   */
  register(factory: ProviderFactory): Release {
    if (this.#factories.has(factory.id)) {
      throw new Error(`A hosting provider named ${factory.id} is already registered.`);
    }
    this.#factories.set(factory.id, factory);
    this.#emit('provider.registered', { id: factory.id });
    let released = false;
    return {
      release: () => {
        if (released || this.#factories.get(factory.id) !== factory) return;
        released = true;
        this.#factories.delete(factory.id);
        for (const [k, c] of this.#connections)
          if (c.factory === factory.id) this.#connections.delete(k);
        this.#emit('provider.unregistered', { id: factory.id });
      },
    };
  }

  /** Registered factories in registration order. */
  factories(): readonly ProviderFactory[] {
    return [...this.#factories.values()];
  }

  /** The factory with `id`. */
  factory(id: string): ProviderFactory | undefined {
    return this.#factories.get(id);
  }

  /**
   * Resolves a remote URL: the account (by host and owner) and its provider, or a provider
   * that serves the host without configuration (anonymous).
   *
   * @returns `undefined` for local paths, unknown hosts and URLs that name no repository.
   */
  resolve(remoteUrl: string, accounts: readonly HostingAccount[]): ProviderResolution | undefined {
    const parsed = parseRemoteUrl(remoteUrl);
    if (parsed === undefined) return undefined;
    const known = accounts.filter((a) => this.#factories.has(a.providerId));
    // The owner decides between accounts, but parsing the owner needs the provider's layout:
    // try each provider that has an account on this host.
    const providerIds = [
      ...new Set(known.filter((a) => sameHost(a.host, parsed.host)).map((a) => a.providerId)),
    ];
    let fallback: ProviderResolution | undefined;
    for (const id of providerIds) {
      const factory = this.#factories.get(id);
      if (factory === undefined) continue;
      const repo = this.#repoId(factory, parsed);
      if (repo === undefined) continue;
      const account = matchAccount(known, repo, id);
      if (account === undefined) continue;
      const res = { factory, account, repo, provider: this.#connection(factory, account) };
      if (account.owners.length > 0 && ownerMatches(account.owners, repo.owner)) return res;
      fallback ??= res;
    }
    if (fallback !== undefined) return fallback;
    for (const factory of this.#factories.values()) {
      if (!factory.matches(parsed.host)) continue;
      const repo = this.#repoId(factory, parsed);
      if (repo === undefined) continue;
      return {
        factory,
        account: null,
        repo,
        provider: this.#anonymous(factory, parsed.host, undefined),
      };
    }
    return undefined;
  }

  /** The provider for a remote URL (see {@link resolve}). */
  for(remoteUrl: string, accounts: readonly HostingAccount[]): HostingProviderPort | undefined {
    return this.resolve(remoteUrl, accounts)?.provider;
  }

  /** The cached connection of `account`; `undefined` when its provider is not registered. */
  forAccount(account: HostingAccount): HostingProviderPort | undefined {
    const factory = this.#factories.get(account.providerId);
    return factory === undefined ? undefined : this.#connection(factory, account);
  }

  /** An anonymous connection to `host` (public data only). */
  anonymous(providerId: string, host: string, baseUrl?: string): HostingProviderPort | undefined {
    const factory = this.#factories.get(providerId);
    return factory === undefined ? undefined : this.#anonymous(factory, host, baseUrl);
  }

  /**
   * A one-off connection with an explicit token, for verifying a token before the account
   * exists. Not cached; behind the host's circuit breaker like every connection.
   */
  withToken(
    providerId: string,
    host: string,
    baseUrl: string | undefined,
    token: Secret,
  ): HostingProviderPort | undefined {
    const factory = this.#factories.get(providerId);
    if (factory === undefined) return undefined;
    return this.#build(factory, normalizeHost(host), baseUrl, () => Promise.resolve(ok(token)));
  }

  /** Drops the cached connection of an account (after removal or a token change). */
  forget(accountId: string): void {
    this.#connections.delete(`account\n${accountId}`);
  }

  /** The circuit breaker of `providerId` on `host`. */
  breaker(providerId: string, host: string): CircuitBreaker {
    const key = `${providerId}\n${normalizeHost(host)}`;
    let b = this.#breakers.get(key);
    if (b === undefined) {
      b = new CircuitBreaker(
        `${providerId}:${normalizeHost(host)}`,
        this.#deps.clock,
        this.#deps.breaker,
      );
      b.events.on('circuit.opened', (e) => {
        this.#emit('circuit.opened', e);
      });
      b.events.on('circuit.halfOpened', (e) => {
        this.#emit('circuit.halfOpened', e);
      });
      b.events.on('circuit.closed', (e) => {
        this.#emit('circuit.closed', e);
      });
      this.#breakers.set(key, b);
    }
    return b;
  }

  /** Drops every cached connection and listener. Idempotent. */
  dispose(): void {
    this.#connections.clear();
    for (const b of this.#breakers.values()) b.events.clear();
    this.#breakers.clear();
    this.events.clear();
  }

  #repoId(
    factory: ProviderFactory,
    parsed: NonNullable<ReturnType<typeof parseRemoteUrl>>,
  ): HostedRepoId | undefined {
    return factory.parseRemotePath === undefined
      ? genericRepoId(parsed)
      : factory.parseRemotePath(parsed);
  }

  #connection(factory: ProviderFactory, account: HostingAccount): HostingProviderPort {
    const key = `account\n${account.id}`;
    const cached = this.#connections.get(key);
    if (cached !== undefined) return cached.port;
    const port = this.#build(factory, account.host, account.baseUrl, (o) =>
      this.#deps.token(account, o),
    );
    this.#connections.set(key, { factory: factory.id, port });
    return port;
  }

  #build(
    factory: ProviderFactory,
    host: string,
    baseUrl: string | undefined,
    token: ProviderContext['token'],
  ): HostingProviderPort {
    const ctx: ProviderContext = {
      http: this.#deps.http,
      clock: this.#deps.clock,
      logger: this.#deps.logger,
      host,
      ...(baseUrl === undefined ? {} : { baseUrl }),
      token,
    };
    return withCircuitBreaker(factory.create(ctx), this.breaker(factory.id, host));
  }

  #anonymous(
    factory: ProviderFactory,
    host: string,
    baseUrl: string | undefined,
  ): HostingProviderPort {
    const h = normalizeHost(host);
    const key = `anon\n${factory.id}\n${h}\n${baseUrl ?? ''}`;
    const cached = this.#connections.get(key);
    if (cached !== undefined) return cached.port;
    const port = this.#build(factory, h, baseUrl, () => Promise.resolve(ok(null)));
    this.#connections.set(key, { factory: factory.id, port });
    return port;
  }

  #emit<K extends keyof ProviderRegistryEvents>(k: K, e: ProviderRegistryEvents[K]): void {
    try {
      this.events.emit(k, e);
    } catch (x: unknown) {
      this.#deps.logger.error('hosting registry listener failed', { error: x });
    }
  }
}
