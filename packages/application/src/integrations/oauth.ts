/**
 * `OAuthService`: connects hosting accounts with OAuth 2 in the system browser (Strategy per
 * flow): the authorization-code flow with PKCE over a loopback redirect (RFC 7636, RFC 8252
 * §7.3) and the device authorization flow (RFC 8628). Tokens go straight into
 * `AccountService.connect`; they never appear in events, errors or logs.
 */
import {
  AppError,
  EventBus,
  deferred,
  err,
  linkSignals,
  ok,
  onAbort,
  secret,
  timeoutSignal,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
  type Secret,
} from '@git-averse/kernel';
import type { ClockPort, HttpClientPort, HttpResponse } from '@git-averse/ports';

import type { AccountService, OAuthTokenSet } from './accounts.js';
import { sha256 } from './internal/sha256.js';
import {
  abortedResult,
  base64url,
  formDecode,
  formEncode,
  integrationError,
  integrationFail,
  normalizeHost,
} from './internal/support.js';
import type {
  LoopbackCallback,
  LoopbackListener,
  LoopbackListenerPort,
  OAuthEndpoints,
  SecureRandomPort,
} from './ports.js';
import type { HostingAccount, ProviderRegistry } from './registry.js';

/** The registered OAuth application for a provider and host (from the host's configuration). */
export interface OAuthClient {
  readonly clientId: string;
  /** Only for providers that require it even with PKCE; treated as a secret. */
  readonly clientSecret?: Secret;
}

/** Looks up the OAuth application for `providerId` on `host`; `undefined`: none configured. */
export type OAuthClientSource = (providerId: string, host: string) => OAuthClient | undefined;

/** Which flow to run. `auto`: PKCE when a loopback listener exists, else the device flow. */
export type OAuthFlowKind = 'pkce' | 'device';

/** Input of {@link OAuthService.start}. */
export interface OAuthStartRequest {
  readonly providerId: string;
  /** Default: the provider's first default host. */
  readonly host?: string;
  readonly baseUrl?: string;
  readonly flow?: OAuthFlowKind | 'auto';
  readonly owners?: readonly string[];
  readonly makeDefault?: boolean;
}

/** What the host shows while a flow runs (opening `authorizeUrl` / showing the user code). */
export type OAuthFlowInfo =
  | {
      readonly flowId: string;
      readonly kind: 'pkce';
      readonly providerId: string;
      readonly host: string;
      /** Open in the system browser. */
      readonly authorizeUrl: string;
      readonly expiresAt: number;
    }
  | {
      readonly flowId: string;
      readonly kind: 'device';
      readonly providerId: string;
      readonly host: string;
      readonly userCode: string;
      readonly verificationUri: string;
      readonly verificationUriComplete?: string;
      readonly expiresAt: number;
    };

/** A running flow. `result` settles once; `cancel()` ends it with `Cancelled`. */
export interface OAuthFlow {
  readonly info: OAuthFlowInfo;
  readonly result: Promise<Result<HostingAccount>>;
  cancel(): void;
}

/** Events of {@link OAuthService} (F-102 connect dialogs; correlated by `flowId`). */
export interface OAuthEvents {
  'oauth.started': { readonly info: OAuthFlowInfo };
  'oauth.completed': { readonly flowId: string; readonly accountId: string };
  'oauth.failed': { readonly flowId: string; readonly code: string; readonly reason?: string };
}

/** Dependencies of {@link OAuthService}. */
export interface OAuthServiceDeps {
  readonly http: HttpClientPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly random: SecureRandomPort;
  readonly registry: ProviderRegistry;
  readonly accounts: Pick<AccountService, 'connect'>;
  readonly clients: OAuthClientSource;
  /** Absent: only the device flow is available. */
  readonly loopback?: LoopbackListenerPort;
  /** How long the browser flow may take (default 5 minutes). */
  readonly timeoutMs?: number;
  /** Redirect path (default `/callback`). */
  readonly redirectPath?: string;
}

/** PKCE verifier and S256 challenge (RFC 7636 §4.1–4.2). */
export interface PkcePair {
  readonly verifier: string;
  readonly challenge: string;
}

/** Builds a PKCE pair from 32 random bytes (a 43-character verifier). */
export function createPkce(random: SecureRandomPort): PkcePair {
  const verifier = base64url(random.bytes(32));
  return { verifier, challenge: pkceChallenge(verifier) };
}

/** `BASE64URL(SHA256(ASCII(verifier)))`. */
export function pkceChallenge(verifier: string): string {
  return base64url(sha256(new TextEncoder().encode(verifier)));
}

/** Constant-time string comparison (the `state` check must not leak a prefix by timing). */
export function safeEqual(a: string, b: string): boolean {
  let diff = a.length ^ b.length;
  const n = Math.max(a.length, b.length);
  for (let i = 0; i < n; i++) diff |= (a.charCodeAt(i) || 0) ^ (b.charCodeAt(i) || 0);
  return diff === 0;
}

/** Appends query parameters to a URL that may already have some. */
export function withQuery(url: string, params: Readonly<Record<string, string>>): string {
  const hash = url.indexOf('#');
  const base = hash < 0 ? url : url.slice(0, hash);
  const sep = base.includes('?') ? (base.endsWith('?') || base.endsWith('&') ? '' : '&') : '?';
  return `${base}${sep}${formEncode(params)}`;
}

/** Wrong-`state` requests tolerated before the flow fails (they are answered and ignored). */
const maxStrayCallbacks = 5;
/** Consecutive transient failures while polling the device flow before it gives up. */
const maxPollFailures = 5;
const deviceGrant = 'urn:ietf:params:oauth:grant-type:device_code';
const maxTokenResponseBytes = 64 * 1024;

interface TokenAnswer {
  readonly fields: Readonly<Record<string, unknown>>;
}

function str(fields: Readonly<Record<string, unknown>>, k: string): string | undefined {
  const v = fields[k];
  return typeof v === 'string' && v.length > 0 ? v : undefined;
}

function num(fields: Readonly<Record<string, unknown>>, k: string): number | undefined {
  const v = fields[k];
  const n = typeof v === 'number' ? v : typeof v === 'string' ? Number(v) : Number.NaN;
  return Number.isFinite(n) && n >= 0 ? n : undefined;
}

function decodeAnswer(res: HttpResponse): Result<TokenAnswer> {
  const text = new TextDecoder('utf-8', { fatal: false }).decode(res.body).trim();
  const type = res.headers['content-type'] ?? '';
  if (type.includes('json') || text.startsWith('{')) {
    try {
      const parsed: unknown = JSON.parse(text);
      if (typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed)) {
        // A JSON object: every value is checked by `str`/`num` before use.
        return ok({ fields: parsed as Record<string, unknown> });
      }
    } catch {
      // Fall through to the ParseError below.
    }
  } else if (type.includes('x-www-form-urlencoded') || /^[\w.%+-]+=/.test(text)) {
    return ok({ fields: formDecode(text) });
  }
  return integrationFail(
    'ParseError',
    'oauth.badResponse',
    'The sign-in server sent an unreadable answer.',
    {
      status: res.status,
    },
  );
}

function oauthError(code: string, description: string | undefined): AppError {
  return integrationError('AuthFailed', 'oauth.refused', 'The sign-in was refused ({error}).', {
    reason: code === 'access_denied' ? 'denied' : 'oauthError',
    oauthError: code,
    ...(description === undefined ? {} : { description }),
  });
}

function tokenSet(
  fields: Readonly<Record<string, unknown>>,
  now: number,
  requested: readonly string[],
): Result<OAuthTokenSet> {
  const access = str(fields, 'access_token');
  if (access === undefined) {
    return integrationFail('ParseError', 'oauth.noToken', 'The sign-in server sent no token.');
  }
  const refresh = str(fields, 'refresh_token');
  const expiresIn = num(fields, 'expires_in');
  const scope = str(fields, 'scope');
  return ok({
    accessToken: secret(access),
    ...(refresh === undefined ? {} : { refreshToken: secret(refresh) }),
    ...(expiresIn === undefined || expiresIn === 0 ? {} : { expiresAt: now + expiresIn * 1000 }),
    scopes:
      scope === undefined ? [...requested] : scope.split(/[\s,]+/).filter((s) => s.length > 0),
  });
}

interface ResolvedClient {
  readonly providerId: string;
  readonly host: string;
  readonly baseUrl?: string;
  readonly endpoints: OAuthEndpoints;
  readonly client: OAuthClient;
}

/** OAuth sign-in flows (PKCE loopback and device flow) and token refresh. */
export class OAuthService {
  readonly events = new EventBus<OAuthEvents>();
  readonly #deps: OAuthServiceDeps;
  readonly #flows = new Map<string, OAuthFlow>();

  constructor(deps: OAuthServiceDeps) {
    this.#deps = deps;
  }

  /** The flows still running. */
  active(): readonly OAuthFlowInfo[] {
    return [...this.#flows.values()].map((f) => f.info);
  }

  /** Cancels a running flow; false when it is unknown or finished. */
  cancel(flowId: string): boolean {
    const f = this.#flows.get(flowId);
    if (f === undefined) return false;
    f.cancel();
    return true;
  }

  /**
   * Starts a flow. The returned flow's `result` resolves with the connected account.
   *
   * @returns Err with `NotFound` (unknown provider), `Unsupported` (no OAuth for the provider or
   * host, no client configured, or the requested flow is unavailable), `Io` (no loopback port,
   * device authorization request failed), `AuthFailed`, `ParseError`. `result` resolves with
   * Err `AuthFailed` (`reason: 'denied' | 'stateMismatch' | 'oauthError'`), `Timeout`,
   * `Cancelled`, or the account service's errors.
   */
  async start(req: OAuthStartRequest, o?: CallOptions): AsyncResult<OAuthFlow> {
    const aborted = abortedResult(o?.signal);
    if (aborted !== undefined) return aborted;
    const resolved = this.#resolve(req.providerId, req.host, req.baseUrl);
    if (!resolved.ok) return resolved;
    const c = resolved.value;
    const want = req.flow ?? 'auto';
    const canPkce = this.#deps.loopback !== undefined && c.endpoints.pkce !== false;
    const canDevice = c.endpoints.deviceAuthorizationUrl !== undefined;
    let kind: OAuthFlowKind;
    if (want === 'auto') {
      if (canPkce) kind = 'pkce';
      else if (canDevice) kind = 'device';
      else return unsupported('noFlow', req.providerId);
    } else if (want === 'pkce' ? canPkce : canDevice) {
      kind = want;
    } else {
      return unsupported(want, req.providerId);
    }
    const flowId = base64url(this.#deps.random.bytes(12));
    const r =
      kind === 'pkce'
        ? await this.#startPkce(flowId, c, req, o)
        : await this.#startDevice(flowId, c, req, o);
    if (!r.ok) {
      this.#emit('oauth.failed', { flowId, code: r.error.code });
      return r;
    }
    return ok(r.value);
  }

  /**
   * Exchanges a refresh token (RFC 6749 §6); the account service calls this when a token
   * expires.
   *
   * @returns new tokens; Err with `AuthFailed` (refresh token refused), `Unsupported`, `Io`.
   */
  async refresh(
    account: HostingAccount,
    refreshToken: Secret,
    o?: CallOptions,
  ): AsyncResult<OAuthTokenSet> {
    const resolved = this.#resolve(account.providerId, account.host, account.baseUrl);
    if (!resolved.ok) return resolved;
    const c = resolved.value;
    const answer = await this.#post(
      c.endpoints.tokenUrl,
      {
        grant_type: 'refresh_token',
        refresh_token: refreshToken,
        client_id: c.client.clientId,
        ...(c.client.clientSecret === undefined ? {} : { client_secret: c.client.clientSecret }),
      },
      o,
    );
    if (!answer.ok) return answer;
    const e = str(answer.value.fields, 'error');
    if (e !== undefined) return err(oauthError(e, str(answer.value.fields, 'error_description')));
    return tokenSet(answer.value.fields, this.#deps.clock.now(), account.scopes);
  }

  /** Cancels every running flow. Idempotent. */
  dispose(): void {
    for (const f of [...this.#flows.values()]) f.cancel();
  }

  #resolve(
    providerId: string,
    rawHost: string | undefined,
    baseUrl: string | undefined,
  ): Result<ResolvedClient> {
    const factory = this.#deps.registry.factory(providerId);
    if (factory === undefined) {
      return integrationFail('NotFound', 'provider.unknown', 'Unknown hosting provider {id}.', {
        id: providerId,
      });
    }
    const h = rawHost ?? factory.defaultHosts[0];
    if (h === undefined) {
      return integrationFail(
        'InvalidArgument',
        'account.hostRequired',
        'Enter the server address.',
      );
    }
    const host = normalizeHost(h);
    const endpoints = factory.oauth?.(host, baseUrl);
    if (endpoints === undefined) return unsupported('noOAuth', providerId);
    const client = this.#deps.clients(providerId, host);
    if (client === undefined || client.clientId.length === 0)
      return unsupported('noClient', providerId);
    return ok({
      providerId,
      host,
      ...(baseUrl === undefined ? {} : { baseUrl }),
      endpoints,
      client,
    });
  }

  async #startPkce(
    flowId: string,
    c: ResolvedClient,
    req: OAuthStartRequest,
    o?: CallOptions,
  ): AsyncResult<OAuthFlow> {
    const loopback = this.#deps.loopback;
    if (loopback === undefined) return unsupported('pkce', c.providerId);
    const listening = await loopback.listen(this.#deps.redirectPath ?? '/callback', o);
    if (!listening.ok) return listening;
    const listener = listening.value;
    const pkce = createPkce(this.#deps.random);
    secret(pkce.verifier);
    const state = base64url(this.#deps.random.bytes(24));
    const timeoutMs = this.#deps.timeoutMs ?? 300_000;
    const authorizeUrl = withQuery(c.endpoints.authorizeUrl, {
      response_type: 'code',
      client_id: c.client.clientId,
      redirect_uri: listener.redirectUri,
      scope: c.endpoints.scopes.join(c.endpoints.scopeSeparator ?? ' '),
      state,
      code_challenge: pkce.challenge,
      code_challenge_method: 'S256',
    });
    const info: OAuthFlowInfo = {
      flowId,
      kind: 'pkce',
      providerId: c.providerId,
      host: c.host,
      authorizeUrl,
      expiresAt: this.#deps.clock.now() + timeoutMs,
    };
    return ok(
      this.#run(info, timeoutMs, listener, (signal) =>
        this.#awaitRedirect(listener, state, pkce.verifier, c, req, signal),
      ),
    );
  }

  async #awaitRedirect(
    listener: LoopbackListener,
    state: string,
    verifier: string,
    c: ResolvedClient,
    req: OAuthStartRequest,
    signal: AbortSignal,
  ): AsyncResult<HostingAccount> {
    let stray = 0;
    for (;;) {
      const next = await listener.next({ signal });
      if (!next.ok) return next;
      const cb = next.value;
      const got = cb.query['state'];
      if (got === undefined || !safeEqual(got, state)) {
        fail(cb, 'This sign-in link is not valid. Start again from Git-Averse.');
        stray++;
        if (stray >= maxStrayCallbacks) {
          return integrationFail(
            'AuthFailed',
            'oauth.stateMismatch',
            'The sign-in could not be verified.',
            {
              reason: 'stateMismatch',
            },
          );
        }
        continue;
      }
      const e = cb.query['error'];
      if (e !== undefined) {
        fail(cb, 'The sign-in was not completed. You can close this window.');
        return err(oauthError(e, cb.query['error_description']));
      }
      const code = cb.query['code'];
      if (code === undefined || code.length === 0) {
        fail(cb, 'The sign-in answer was incomplete. Start again from Git-Averse.');
        return integrationFail('ParseError', 'oauth.noCode', 'The sign-in answer had no code.');
      }
      secret(code);
      const tokens = await this.#exchange(
        c,
        {
          grant_type: 'authorization_code',
          code,
          redirect_uri: listener.redirectUri,
          code_verifier: verifier,
        },
        signal,
      );
      if (!tokens.ok) {
        fail(cb, 'The sign-in failed. You can close this window and try again.');
        return tokens;
      }
      const account = await this.#connect(c, req, tokens.value, signal);
      if (account.ok)
        cb.respond({
          outcome: 'success',
          message: 'Signed in. You can close this window and return to Git-Averse.',
        });
      else fail(cb, 'The account could not be connected. You can close this window.');
      return account;
    }
  }

  async #startDevice(
    flowId: string,
    c: ResolvedClient,
    req: OAuthStartRequest,
    o?: CallOptions,
  ): AsyncResult<OAuthFlow> {
    const url = c.endpoints.deviceAuthorizationUrl;
    if (url === undefined) return unsupported('device', c.providerId);
    const answer = await this.#post(
      url,
      {
        client_id: c.client.clientId,
        scope: c.endpoints.scopes.join(c.endpoints.scopeSeparator ?? ' '),
      },
      o,
    );
    if (!answer.ok) return answer;
    const f = answer.value.fields;
    const e = str(f, 'error');
    if (e !== undefined) return err(oauthError(e, str(f, 'error_description')));
    const deviceCode = str(f, 'device_code');
    const userCode = str(f, 'user_code');
    const verificationUri = str(f, 'verification_uri') ?? str(f, 'verification_url');
    if (deviceCode === undefined || userCode === undefined || verificationUri === undefined) {
      return integrationFail(
        'ParseError',
        'oauth.badDeviceAnswer',
        'The sign-in server sent an incomplete answer.',
      );
    }
    secret(deviceCode);
    const expiresInMs = (num(f, 'expires_in') ?? 900) * 1000;
    const intervalMs = Math.max(1, num(f, 'interval') ?? 5) * 1000;
    const complete = str(f, 'verification_uri_complete');
    const info: OAuthFlowInfo = {
      flowId,
      kind: 'device',
      providerId: c.providerId,
      host: c.host,
      userCode,
      verificationUri,
      ...(complete === undefined ? {} : { verificationUriComplete: complete }),
      expiresAt: this.#deps.clock.now() + expiresInMs,
    };
    return ok(
      this.#run(info, expiresInMs, undefined, (signal) =>
        this.#poll(c, req, deviceCode, intervalMs, signal),
      ),
    );
  }

  async #poll(
    c: ResolvedClient,
    req: OAuthStartRequest,
    deviceCode: string,
    intervalMs: number,
    signal: AbortSignal,
  ): AsyncResult<HostingAccount> {
    let interval = intervalMs;
    let failures = 0;
    for (;;) {
      const slept = await sleep(this.#deps.clock, interval, signal);
      if (!slept.ok) return slept;
      const answer = await this.#post(
        c.endpoints.tokenUrl,
        {
          grant_type: deviceGrant,
          device_code: deviceCode,
          client_id: c.client.clientId,
          ...(c.client.clientSecret === undefined ? {} : { client_secret: c.client.clientSecret }),
        },
        { signal },
      );
      if (!answer.ok) {
        if (
          answer.error.code === 'Cancelled' ||
          answer.error.code === 'Timeout' ||
          !answer.error.retryable
        )
          return answer;
        failures++;
        if (failures >= maxPollFailures) return answer;
        continue;
      }
      failures = 0;
      const f = answer.value.fields;
      const e = str(f, 'error');
      if (e === 'authorization_pending') continue;
      if (e === 'slow_down') {
        // RFC 8628 §3.5: add 5 seconds to the interval for this and all later requests.
        interval += 5000;
        continue;
      }
      if (e === 'expired_token') {
        return integrationFail(
          'Timeout',
          'oauth.expired',
          'The sign-in code expired; start again.',
          { reason: 'expired' },
          false,
        );
      }
      if (e !== undefined) return err(oauthError(e, str(f, 'error_description')));
      const tokens = tokenSet(f, this.#deps.clock.now(), c.endpoints.scopes);
      if (!tokens.ok) return tokens;
      return this.#connect(c, req, tokens.value, signal);
    }
  }

  #run(
    info: OAuthFlowInfo,
    timeoutMs: number,
    listener: LoopbackListener | undefined,
    body: (signal: AbortSignal) => AsyncResult<HostingAccount>,
  ): OAuthFlow {
    const cancelCtl = new AbortController();
    const timeout = timeoutSignal(this.#deps.clock, timeoutMs);
    const linked = linkSignals(cancelCtl.signal, timeout.signal);
    const done = deferred<Result<HostingAccount>>();
    const flow: OAuthFlow = {
      info,
      result: done.promise,
      cancel: () => {
        cancelCtl.abort(AppError.cancelled());
      },
    };
    this.#flows.set(info.flowId, flow);
    this.#emit('oauth.started', { info });
    const finish = (r: Result<HostingAccount>): void => {
      this.#flows.delete(info.flowId);
      timeout.release();
      linked.release();
      listener?.release();
      if (r.ok) this.#emit('oauth.completed', { flowId: info.flowId, accountId: r.value.id });
      else {
        const reason = r.error.details['reason'];
        this.#emit('oauth.failed', {
          flowId: info.flowId,
          code: r.error.code,
          ...(typeof reason === 'string' ? { reason } : {}),
        });
      }
      done.resolve(r);
    };
    body(linked.signal).then(finish, (e: unknown) => {
      this.#deps.logger.error('oauth flow failed', { error: e });
      finish(
        err(integrationError('Internal', 'oauth.internal', 'The sign-in failed unexpectedly.')),
      );
    });
    return flow;
  }

  async #exchange(
    c: ResolvedClient,
    fields: Readonly<Record<string, string>>,
    signal: AbortSignal,
  ): AsyncResult<OAuthTokenSet> {
    const answer = await this.#post(
      c.endpoints.tokenUrl,
      {
        ...fields,
        client_id: c.client.clientId,
        ...(c.client.clientSecret === undefined ? {} : { client_secret: c.client.clientSecret }),
      },
      { signal },
    );
    if (!answer.ok) return answer;
    const e = str(answer.value.fields, 'error');
    if (e !== undefined) return err(oauthError(e, str(answer.value.fields, 'error_description')));
    return tokenSet(answer.value.fields, this.#deps.clock.now(), c.endpoints.scopes);
  }

  #connect(
    c: ResolvedClient,
    req: OAuthStartRequest,
    t: OAuthTokenSet,
    signal: AbortSignal,
  ): AsyncResult<HostingAccount> {
    return this.#deps.accounts.connect(
      {
        providerId: c.providerId,
        host: c.host,
        ...(c.baseUrl === undefined ? {} : { baseUrl: c.baseUrl }),
        token: t.accessToken,
        auth: 'oauth',
        ...(t.refreshToken === undefined ? {} : { refreshToken: t.refreshToken }),
        ...(t.expiresAt === undefined ? {} : { expiresAt: t.expiresAt }),
        scopes: t.scopes,
        ...(req.owners === undefined ? {} : { owners: req.owners }),
        ...(req.makeDefault === undefined ? {} : { makeDefault: req.makeDefault }),
      },
      { signal },
    );
  }

  /** POSTs a form to an OAuth endpoint; 4xx answers carry OAuth errors and are decoded. */
  async #post(
    url: string,
    fields: Readonly<Record<string, string>>,
    o?: CallOptions,
  ): AsyncResult<TokenAnswer> {
    const res = await this.#deps.http.request(
      {
        method: 'POST',
        url,
        headers: {
          accept: 'application/json',
          'content-type': 'application/x-www-form-urlencoded',
        },
        body: formEncode(fields),
        maxResponseBytes: maxTokenResponseBytes,
      },
      o,
    );
    if (!res.ok) return res;
    if (res.value.status >= 500 || res.value.status === 429) {
      return integrationFail(
        'Io',
        'oauth.serverError',
        'The sign-in server is unavailable ({status}).',
        {
          status: res.value.status,
          ...(res.value.status === 429 ? { reason: 'rateLimited' } : {}),
        },
        true,
      );
    }
    const decoded = decodeAnswer(res.value);
    if (!decoded.ok) return decoded;
    if (res.value.status >= 400 && str(decoded.value.fields, 'error') === undefined) {
      return integrationFail(
        'AuthFailed',
        'oauth.httpError',
        'The sign-in server refused the request ({status}).',
        {
          status: res.value.status,
        },
      );
    }
    return decoded;
  }

  #emit<K extends keyof OAuthEvents>(k: K, e: OAuthEvents[K]): void {
    try {
      this.events.emit(k, e);
    } catch (x: unknown) {
      this.#deps.logger.error('oauth listener failed', { error: x });
    }
  }
}

function fail(cb: LoopbackCallback, message: string): void {
  cb.respond({ outcome: 'failure', message });
}

function unsupported(flow: string, providerId: string): Result<never> {
  return integrationFail(
    'Unsupported',
    'oauth.unsupported',
    'Sign-in in the browser is not available for {provider}; use a token.',
    {
      reason: flow,
      provider: providerId,
    },
  );
}

/** Waits `ms` on the injected clock; Err(Cancelled | Timeout) when `signal` aborts first. */
export function sleep(clock: ClockPort, ms: number, signal: AbortSignal): AsyncResult<void> {
  const aborted = abortedResult(signal);
  if (aborted !== undefined) return Promise.resolve(aborted);
  const d = deferred<Result<void>>();
  const handles: { abort?: Release } = {};
  const timer = clock.setTimeout(() => {
    handles.abort?.release();
    d.resolve(ok(undefined));
  }, ms);
  handles.abort = onAbort(signal, () => {
    timer.release();
    d.resolve(abortedResult(signal) ?? ok(undefined));
  });
  return d.promise;
}
