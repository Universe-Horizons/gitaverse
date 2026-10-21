/**
 * `AccountService`: hosting accounts, several per provider and host (F-111). Account records
 * (no secrets) live in the document store; tokens live in the `CredentialStorePort` under
 * `https://<login>@<host>/`, with OAuth refresh tokens and expiry in the credential's
 * `oauthRefreshToken` / `passwordExpiryUtc` attributes.
 */
import { z } from 'zod';

import {
  EventBus,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Result,
  type Secret,
} from '@git-averse/kernel';
import type { ClockPort, DocumentStorePort } from '@git-averse/ports';

import type { CredentialStorePort, GitCredential } from '../remote/index.js';

import { loadDocument, updateDocument } from './internal/documents.js';
import { hasControlChar, integrationFail, normalizeHost, sameText } from './internal/support.js';
import { matchAccount, type HostingAccount, type ProviderRegistry } from './registry.js';

/** Name of the accounts document. */
export const accountsDocumentName = 'integrations/accounts';

const accountSchema = z
  .object({
    id: z.string().min(1),
    providerId: z.string().min(1),
    host: z.string().min(1),
    baseUrl: z.string().url().optional(),
    login: z.string().min(1),
    displayName: z.string().optional(),
    avatarUrl: z.string().optional(),
    auth: z.enum(['oauth', 'pat']),
    scopes: z.array(z.string()),
    owners: z.array(z.string()),
    isDefault: z.boolean(),
    addedAt: z.number().finite(),
  })
  .strict();

/** Drops absent optional fields (`exactOptionalPropertyTypes`) and freezes nothing. */
function toAccount(a: z.infer<typeof accountSchema>): HostingAccount {
  const { baseUrl, displayName, avatarUrl, ...rest } = a;
  return {
    ...rest,
    ...(baseUrl === undefined ? {} : { baseUrl }),
    ...(displayName === undefined ? {} : { displayName }),
    ...(avatarUrl === undefined ? {} : { avatarUrl }),
  };
}

interface AccountsDoc {
  readonly version: 1;
  readonly accounts: readonly HostingAccount[];
}

const accountsDocSchema: z.ZodType<AccountsDoc, z.ZodTypeDef, unknown> = z
  .object({ version: z.literal(1), accounts: z.array(accountSchema) })
  .transform((d) => ({ version: d.version, accounts: d.accounts.map(toAccount) }));

const emptyDoc = (): AccountsDoc => ({ version: 1, accounts: [] });

/** Tokens an OAuth flow (or a refresh) produced. */
export interface OAuthTokenSet {
  readonly accessToken: Secret;
  readonly refreshToken?: Secret;
  /** Milliseconds since the epoch; absent: does not expire. */
  readonly expiresAt?: number;
  readonly scopes: readonly string[];
}

/** Refreshes an expired OAuth token (`OAuthService.refresh`). */
export type TokenRefresher = (
  account: HostingAccount,
  refreshToken: Secret,
  o?: CallOptions,
) => AsyncResult<OAuthTokenSet>;

/** Input of {@link AccountService.connect}. */
export interface ConnectAccountRequest {
  readonly providerId: string;
  /** Default: the provider's first default host (SaaS). Required for self-hosted providers. */
  readonly host?: string;
  /** API/web base URL of a self-hosted instance (`https://ghe.example.com/api/v3`). */
  readonly baseUrl?: string;
  readonly token: Secret;
  readonly auth?: 'oauth' | 'pat';
  readonly refreshToken?: Secret;
  /** Milliseconds since the epoch. */
  readonly expiresAt?: number;
  readonly scopes?: readonly string[];
  readonly owners?: readonly string[];
  readonly makeDefault?: boolean;
}

/** Input of {@link AccountService.update}. */
export interface AccountPatch {
  readonly owners?: readonly string[];
  readonly displayName?: string;
}

/** Events of {@link AccountService}. Payloads never carry tokens. */
export interface AccountEvents {
  'account.connected': { readonly account: HostingAccount };
  'account.updated': { readonly account: HostingAccount };
  'account.disconnected': {
    readonly id: string;
    readonly providerId: string;
    readonly host: string;
  };
}

/** Dependencies of {@link AccountService}. */
export interface AccountServiceDeps {
  readonly store: DocumentStorePort;
  /** Token storage (the host's secure store or the git credential helpers). */
  readonly tokens: CredentialStorePort;
  readonly registry: ProviderRegistry;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly refresher?: TokenRefresher;
  /** Refresh this long before expiry (default 60 s). */
  readonly refreshSkewMs?: number;
}

/** `providerId:host:login`, lower case. */
export function accountId(providerId: string, host: string, login: string): string {
  return `${providerId}:${normalizeHost(host)}:${login}`.toLowerCase();
}

/** The credential-store URL of an account's token. */
export function tokenUrl(account: Pick<HostingAccount, 'host' | 'login'>): string {
  return `https://${encodeURIComponent(account.login)}@${account.host}/`;
}

function cleanOwners(owners: readonly string[]): Result<readonly string[]> {
  const out: string[] = [];
  for (const raw of owners) {
    const o = raw.trim().replace(/^\/+|\/+$/g, '');
    if (o.length === 0) continue;
    if (/\s/.test(o) || hasControlChar(o) || o.length > 255) {
      return integrationFail('InvalidArgument', 'account.invalidOwner', 'Invalid owner {owner}.', {
        owner: raw,
      });
    }
    if (!out.some((x) => sameText(x, o))) out.push(o);
  }
  return ok(out);
}

function validBaseUrl(url: string): boolean {
  if (url.length > 2048) return false;
  const m = /^(https?):\/\/([^/?#@\s]+)(\/[^?#\s]*)?$/i.exec(url);
  return m !== null;
}

/** Hosting accounts and their tokens (F-111). */
export class AccountService {
  readonly events = new EventBus<AccountEvents>();
  readonly #deps: AccountServiceDeps;
  #refresher: TokenRefresher | undefined;
  readonly #refreshing = new Map<string, Promise<Result<Secret | null>>>();

  constructor(deps: AccountServiceDeps) {
    this.#deps = deps;
    this.#refresher = deps.refresher;
  }

  /** Sets the OAuth refresher (wiring: the OAuth service needs this service first). */
  useRefresher(refresher: TokenRefresher): void {
    this.#refresher = refresher;
  }

  /** Every account, oldest first. Err with `ParseError` when the stored data is invalid. */
  async list(o?: CallOptions): AsyncResult<readonly HostingAccount[]> {
    const r = await loadDocument(
      this.#deps.store,
      accountsDocumentName,
      accountsDocSchema,
      emptyDoc,
      o,
    );
    if (!r.ok) return r;
    return ok(r.value.value.accounts.slice().sort((a, b) => a.addedAt - b.addedAt));
  }

  /** One account; Err with `NotFound`. */
  async get(id: string, o?: CallOptions): AsyncResult<HostingAccount> {
    const all = await this.list(o);
    if (!all.ok) return all;
    const a = all.value.find((x) => x.id === id);
    return a === undefined ? notFound(id) : ok(a);
  }

  /** The account for a repository on `host` owned by `owner` (F-111). */
  async match(
    host: string,
    owner: string,
    providerId?: string,
    o?: CallOptions,
  ): AsyncResult<HostingAccount | undefined> {
    const all = await this.list(o);
    if (!all.ok) return all;
    return ok(matchAccount(all.value, { host, owner }, providerId));
  }

  /**
   * Verifies `token` (`currentUser`), stores it and records the account; connecting the same
   * login again replaces its token and keeps its settings.
   *
   * @returns the account; Err with `NotFound` (unknown provider), `InvalidArgument` (no host
   * for a self-hosted provider, bad base URL or owners), `AuthFailed` (token refused), the
   * credential store's and the provider's errors. Nothing is stored when verification fails;
   * when recording fails after the token was stored, the token is erased again.
   */
  async connect(req: ConnectAccountRequest, o?: CallOptions): AsyncResult<HostingAccount> {
    const factory = this.#deps.registry.factory(req.providerId);
    if (factory === undefined) {
      return integrationFail('NotFound', 'provider.unknown', 'Unknown hosting provider {id}.', {
        id: req.providerId,
      });
    }
    const rawHost = req.host ?? factory.defaultHosts[0];
    if (rawHost === undefined || rawHost.trim().length === 0) {
      return integrationFail(
        'InvalidArgument',
        'account.hostRequired',
        'Enter the server address.',
      );
    }
    const host = normalizeHost(rawHost);
    if (
      !/^[\p{L}\p{N}._-]+(?::\d{1,5})?$/u.test(host) &&
      !/^\[[0-9a-f:.]+\](?::\d+)?$/i.test(host)
    ) {
      return integrationFail('InvalidArgument', 'account.invalidHost', 'Invalid server address.');
    }
    if (req.baseUrl !== undefined && !validBaseUrl(req.baseUrl)) {
      return integrationFail('InvalidArgument', 'account.invalidBaseUrl', 'Invalid server URL.');
    }
    if (req.token.length === 0) {
      return integrationFail('InvalidArgument', 'account.emptyToken', 'Enter a token.');
    }
    const owners = cleanOwners(req.owners ?? []);
    if (!owners.ok) return owners;
    const conn = this.#deps.registry.withToken(req.providerId, host, req.baseUrl, req.token);
    if (conn === undefined)
      return integrationFail('NotFound', 'provider.unknown', 'Unknown hosting provider.');
    const user = await conn.currentUser(o);
    if (!user.ok) return user;
    const login = user.value.login;
    const cred: GitCredential = {
      protocol: 'https',
      host,
      username: login,
      password: req.token,
      ...(req.expiresAt === undefined
        ? {}
        : { passwordExpiryUtc: Math.floor(req.expiresAt / 1000) }),
      ...(req.refreshToken === undefined ? {} : { oauthRefreshToken: req.refreshToken }),
    };
    const stored = await this.#deps.tokens.approve(cred, o);
    if (!stored.ok) return stored;
    const id = accountId(req.providerId, host, login);
    const now = this.#deps.clock.now();
    const written = await this.#update((doc) => {
      const prev = doc.accounts.find((a) => a.id === id);
      const sameHost = doc.accounts.filter((a) => a.id !== id && a.host === host);
      const isDefault =
        req.makeDefault === true || (prev?.isDefault ?? !sameHost.some((a) => a.isDefault));
      const account: HostingAccount = {
        id,
        providerId: req.providerId,
        host,
        ...(req.baseUrl === undefined
          ? prev?.baseUrl === undefined
            ? {}
            : { baseUrl: prev.baseUrl }
          : { baseUrl: req.baseUrl }),
        login,
        ...(user.value.name === undefined ? {} : { displayName: user.value.name }),
        ...(user.value.avatarUrl === undefined ? {} : { avatarUrl: user.value.avatarUrl }),
        auth: req.auth ?? prev?.auth ?? 'pat',
        scopes: [...(req.scopes ?? prev?.scopes ?? [])],
        owners: req.owners === undefined ? [...(prev?.owners ?? [])] : [...owners.value],
        isDefault,
        addedAt: prev?.addedAt ?? now,
      };
      const others = doc.accounts
        .filter((a) => a.id !== id)
        .map((a) => (isDefault && a.host === host && a.isDefault ? { ...a, isDefault: false } : a));
      return ok({ next: { version: 1 as const, accounts: [...others, account] }, result: account });
    }, o);
    if (!written.ok) {
      const undo = await this.#deps.tokens.reject({ protocol: 'https', host, username: login });
      if (!undo.ok) this.#deps.logger.warn('token rollback failed', { code: undo.error.code });
      return written;
    }
    this.#deps.registry.forget(id);
    this.#emit('account.connected', { account: written.value });
    return written;
  }

  /** Changes owner preferences or the display name. Err with `NotFound`, `InvalidArgument`. */
  async update(id: string, patch: AccountPatch, o?: CallOptions): AsyncResult<HostingAccount> {
    let owners: readonly string[] | undefined;
    if (patch.owners !== undefined) {
      const c = cleanOwners(patch.owners);
      if (!c.ok) return c;
      owners = c.value;
    }
    const r = await this.#update((doc) => {
      const prev = doc.accounts.find((a) => a.id === id);
      if (prev === undefined) return notFound(id);
      const account: HostingAccount = {
        ...prev,
        ...(owners === undefined ? {} : { owners: [...owners] }),
        ...(patch.displayName === undefined ? {} : { displayName: patch.displayName }),
      };
      return ok({
        next: {
          version: 1 as const,
          accounts: doc.accounts.map((a) => (a.id === id ? account : a)),
        },
        result: account,
      });
    }, o);
    if (r.ok) this.#emit('account.updated', { account: r.value });
    return r;
  }

  /** Makes `id` the default account of its host. Err with `NotFound`. */
  async setDefault(id: string, o?: CallOptions): AsyncResult<HostingAccount> {
    const r = await this.#update((doc) => {
      const target = doc.accounts.find((a) => a.id === id);
      if (target === undefined) return notFound(id);
      const accounts = doc.accounts.map((a) =>
        a.host === target.host ? { ...a, isDefault: a.id === id } : a,
      );
      const account = { ...target, isDefault: true };
      return ok({ next: { version: 1 as const, accounts }, result: account });
    }, o);
    if (r.ok) this.#emit('account.updated', { account: r.value });
    return r;
  }

  /**
   * Erases the token and removes the account; the next account on the host becomes its
   * default. The record stays when the token cannot be erased (retry later).
   *
   * @returns Err with `NotFound`, or the credential store's error.
   */
  async disconnect(id: string, o?: CallOptions): AsyncResult<void> {
    const current = await this.get(id, o);
    if (!current.ok) return current;
    const a = current.value;
    const erased = await this.#deps.tokens.reject(
      { protocol: 'https', host: a.host, username: a.login },
      o,
    );
    if (!erased.ok) return erased;
    const r = await this.#update((doc) => {
      const gone = doc.accounts.find((x) => x.id === id);
      const rest = doc.accounts.filter((x) => x.id !== id);
      if (gone?.isDefault === true) {
        const heir = rest.find((x) => x.host === gone.host);
        if (heir !== undefined) {
          return ok({
            next: {
              version: 1 as const,
              accounts: rest.map((x) => (x === heir ? { ...x, isDefault: true } : x)),
            },
            result: undefined,
          });
        }
      }
      return ok({ next: { version: 1 as const, accounts: rest }, result: undefined });
    }, o);
    if (!r.ok) return r;
    this.#deps.registry.forget(id);
    this.#emit('account.disconnected', { id, providerId: a.providerId, host: a.host });
    return ok(undefined);
  }

  /**
   * The access token of `account`, refreshed first when it expires within the skew and a
   * refresh token and refresher exist. Concurrent calls for one account share one lookup (and
   * one refresh), which runs under the first caller's signal.
   *
   * @returns Err with `AuthFailed` (`reason: 'tokenMissing' | 'tokenExpired'`), the credential
   * store's errors, or the refresher's.
   */
  token(account: HostingAccount, o?: CallOptions): AsyncResult<Secret | null> {
    const running = this.#refreshing.get(account.id);
    if (running !== undefined) return running;
    const p = this.#token(account, o).finally(() => {
      this.#refreshing.delete(account.id);
    });
    this.#refreshing.set(account.id, p);
    return p;
  }

  async #token(account: HostingAccount, o?: CallOptions): AsyncResult<Secret | null> {
    const filled = await this.#deps.tokens.fill(tokenUrl(account), o);
    if (!filled.ok) return filled;
    const cred = filled.value;
    if (cred?.password === undefined || cred.password.length === 0) {
      return integrationFail(
        'AuthFailed',
        'account.tokenMissing',
        'The token of {login} on {host} is missing; reconnect the account.',
        { reason: 'tokenMissing', login: account.login, host: account.host, accountId: account.id },
      );
    }
    const expiry = cred.passwordExpiryUtc;
    if (expiry === undefined) return ok(cred.password);
    const skew = this.#deps.refreshSkewMs ?? 60_000;
    if (this.#deps.clock.now() + skew < expiry * 1000) return ok(cred.password);
    const refresher = this.#refresher;
    if (cred.oauthRefreshToken === undefined || refresher === undefined) {
      if (this.#deps.clock.now() < expiry * 1000) return ok(cred.password);
      return expired(account);
    }
    const fresh = await refresher(account, cred.oauthRefreshToken, o);
    if (!fresh.ok) {
      if (fresh.error.code === 'AuthFailed') return expired(account);
      return fresh;
    }
    const next: GitCredential = {
      protocol: 'https',
      host: account.host,
      username: account.login,
      password: fresh.value.accessToken,
      ...(fresh.value.expiresAt === undefined
        ? {}
        : { passwordExpiryUtc: Math.floor(fresh.value.expiresAt / 1000) }),
      oauthRefreshToken: fresh.value.refreshToken ?? cred.oauthRefreshToken,
    };
    const saved = await this.#deps.tokens.approve(next, o);
    if (!saved.ok) {
      // The new token works for this session even if it could not be persisted.
      this.#deps.logger.warn('refreshed token not stored', { code: saved.error.code });
    }
    return ok(fresh.value.accessToken);
  }

  #update<R>(
    mutate: (doc: AccountsDoc) => Result<{ readonly next: AccountsDoc; readonly result: R }>,
    o?: CallOptions,
  ): AsyncResult<R> {
    return updateDocument(
      this.#deps.store,
      accountsDocumentName,
      accountsDocSchema,
      emptyDoc,
      mutate,
      o,
    );
  }

  #emit<K extends keyof AccountEvents>(k: K, e: AccountEvents[K]): void {
    try {
      this.events.emit(k, e);
    } catch (x: unknown) {
      this.#deps.logger.error('account listener failed', { error: x });
    }
  }
}

function notFound(id: string): Result<never> {
  return integrationFail('NotFound', 'account.notFound', 'The account no longer exists.', { id });
}

function expired(account: HostingAccount): Result<never> {
  return integrationFail(
    'AuthFailed',
    'account.tokenExpired',
    'The sign-in of {login} on {host} expired; reconnect the account.',
    { reason: 'tokenExpired', login: account.login, host: account.host, accountId: account.id },
  );
}
