import { Buffer } from 'node:buffer';
import { createHash } from 'node:crypto';

import { describe, expect, it } from 'vitest';

import { AppError, err, secret } from '@git-averse/kernel';
import type { HttpRequest } from '@git-averse/ports';

import { FakeLoopback, SequenceRandom, codeOf, must } from './__fixtures__/fakes.js';
import { annToken, harness } from './__fixtures__/harness.js';
import {
  OAuthService,
  createPkce,
  pkceChallenge,
  safeEqual,
  sleep,
  withQuery,
  type OAuthFlowInfo,
} from './oauth.js';
import type { OAuthEndpoints } from './ports.js';

const endpoints: OAuthEndpoints = {
  authorizeUrl: 'https://fake.example/login/oauth/authorize',
  tokenUrl: 'https://fake.example/login/oauth/access_token',
  deviceAuthorizationUrl: 'https://fake.example/login/device/code',
  scopes: ['repo', 'read:user'],
};

const clientId = 'fake-client-id';

function setup(
  o: {
    loopback?: boolean;
    oauth?: OAuthEndpoints | null;
    client?: boolean;
    clientSecret?: boolean;
  } = {},
) {
  const h = harness(o.oauth === null ? {} : { oauth: o.oauth ?? endpoints });
  const loopback = new FakeLoopback();
  const random = new SequenceRandom();
  const service = new OAuthService({
    http: h.http,
    clock: h.clock,
    logger: h.logger,
    random,
    registry: h.registry,
    accounts: h.accounts,
    clients: (providerId) =>
      o.client === false || providerId !== 'fake'
        ? undefined
        : {
            clientId,
            ...(o.clientSecret === true ? { clientSecret: secret('fake-client-secret') } : {}),
          },
    ...(o.loopback === false ? {} : { loopback }),
    timeoutMs: 60_000,
  });
  const events: string[] = [];
  service.events.on('oauth.started', (e) => events.push(`started ${e.info.kind}`));
  service.events.on('oauth.completed', (e) => events.push(`completed ${e.accountId}`));
  service.events.on('oauth.failed', (e) =>
    events.push(`failed ${e.code}${e.reason === undefined ? '' : ` ${e.reason}`}`),
  );
  return { ...h, loopback, random, service, events };
}

function bodyOf(req: HttpRequest): Record<string, string> {
  return Object.fromEntries(new URLSearchParams(String(req.body)));
}

function query(url: string): Record<string, string> {
  return Object.fromEntries(new URL(url).searchParams);
}

const tokenJson = (access: string, extra: Record<string, unknown> = {}) => ({
  status: 200,
  headers: { 'content-type': 'application/json' },
  body: JSON.stringify({
    access_token: access,
    token_type: 'bearer',
    scope: 'repo,read:user',
    ...extra,
  }),
});

function pkceInfo(info: OAuthFlowInfo) {
  if (info.kind !== 'pkce') throw new Error('expected pkce');
  return info;
}

function deviceInfo(info: OAuthFlowInfo) {
  if (info.kind !== 'device') throw new Error('expected device');
  return info;
}

describe('PKCE helpers', () => {
  it('matches the RFC 7636 appendix B vector', () => {
    expect(pkceChallenge('dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk')).toBe(
      'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM',
    );
  });

  it('createPkce: 43-char base64url verifier from 32 random bytes; challenge is its S256', () => {
    const r = new SequenceRandom();
    const p = createPkce(r);
    expect(r.requests).toEqual([32]);
    expect(p.verifier).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(p.challenge).toBe(createHash('sha256').update(p.verifier).digest('base64url'));
  });

  it('safeEqual and withQuery', () => {
    expect(safeEqual('abc', 'abc')).toBe(true);
    expect(safeEqual('abc', 'abd')).toBe(false);
    expect(safeEqual('abc', 'ab')).toBe(false);
    expect(safeEqual('', '')).toBe(true);
    expect(withQuery('https://h/a', { x: '1 2' })).toBe('https://h/a?x=1%202');
    expect(withQuery('https://h/a?y=1', { x: '1' })).toBe('https://h/a?y=1&x=1');
    expect(withQuery('https://h/a?', { x: '1' })).toBe('https://h/a?x=1');
    expect(withQuery('https://h/a?y=1&', { x: '1' })).toBe('https://h/a?y=1&x=1');
    expect(withQuery('https://h/a#frag', { x: '1' })).toBe('https://h/a?x=1');
  });

  it('sleep resolves after the delay and is cancellable', async () => {
    const { clock } = harness();
    const ac = new AbortController();
    const p = sleep(clock, 100, ac.signal);
    await clock.advance(100);
    expect((await p).ok).toBe(true);
    const q = sleep(clock, 100, ac.signal);
    ac.abort();
    expect(codeOf(await q)).toBe('Cancelled');
    expect(codeOf(await sleep(clock, 100, ac.signal))).toBe('Cancelled');
    expect(clock.pendingTimers).toBe(0);
  });
});

describe('OAuthService: authorization code + PKCE over loopback', () => {
  it('runs the full flow: authorize URL, state check, code exchange with verifier, account connected', async () => {
    const s = setup();
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, (req) => {
      const b = bodyOf(req);
      expect(b['grant_type']).toBe('authorization_code');
      expect(b['client_id']).toBe(clientId);
      expect(b['code']).toBe('fake-code-1');
      expect(b['redirect_uri']).toBe(s.loopback.last.redirectUri);
      expect(req.headers?.['accept']).toBe('application/json');
      // The verifier must hash to the challenge sent in the authorize URL.
      const challenge = createHash('sha256')
        .update(b['code_verifier'] ?? '')
        .digest('base64url');
      expect(challenge).toBe(sentChallenge);
      return tokenJson(annToken, { refresh_token: 'fake-refresh-x', expires_in: 3600 });
    });
    let sentChallenge = '';
    const flow = must(await s.service.start({ providerId: 'fake', owners: ['acme'] }));
    const info = pkceInfo(flow.info);
    const q = query(info.authorizeUrl);
    sentChallenge = q['code_challenge'] ?? '';
    expect(q).toMatchObject({
      response_type: 'code',
      client_id: clientId,
      redirect_uri: s.loopback.last.redirectUri,
      scope: 'repo read:user',
      code_challenge_method: 'S256',
    });
    expect(q['state']).toMatch(/^[A-Za-z0-9_-]{32}$/);
    expect(s.service.active()).toEqual([info]);
    expect(s.service.active()[0]?.host).toBe('fake.example');
    const page = s.loopback.last.deliver({ state: q['state'] ?? '', code: 'fake-code-1' });
    const account = must(await flow.result);
    expect(account).toMatchObject({
      login: 'ann',
      auth: 'oauth',
      owners: ['acme'],
      scopes: ['repo', 'read:user'],
    });
    expect((await page).outcome).toBe('success');
    expect(s.loopback.last.released).toBe(true);
    expect(s.service.active()).toEqual([]);
    const cred = s.tokens.creds.get('fake.example\nann');
    expect(cred?.password).toBe(annToken);
    expect(cred?.oauthRefreshToken).toBe('fake-refresh-x');
    expect(cred?.passwordExpiryUtc).toBe(Math.floor((s.clock.now() + 3_600_000) / 1000));
    expect(s.events).toEqual(['started pkce', `completed ${account.id}`]);
    const logs = JSON.stringify(s.logger.records);
    for (const secretText of [annToken, 'fake-code-1', 'fake-refresh-x'])
      expect(logs).not.toContain(secretText);
  });

  it('ignores redirects with a wrong or missing state (answering them), then accepts the right one', async () => {
    const s = setup();
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, tokenJson(annToken));
    const flow = must(await s.service.start({ providerId: 'fake', flow: 'pkce' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    const forged = await s.loopback.last.deliver({ state: 'forged', code: 'evil' });
    expect(forged.outcome).toBe('failure');
    expect((await s.loopback.last.deliver({ code: 'evil' })).outcome).toBe('failure');
    expect(s.http.requests).toHaveLength(0);
    const page = s.loopback.last.deliver({ state, code: 'fake-good' });
    must(await flow.result);
    expect((await page).outcome).toBe('success');
    expect(s.http.requests).toHaveLength(1);
  });

  it('fails with AuthFailed (stateMismatch) after five stray redirects', async () => {
    const s = setup();
    const flow = must(await s.service.start({ providerId: 'fake' }));
    for (let i = 0; i < 5; i++) void s.loopback.last.deliver({ state: `x${String(i)}`, code: 'c' });
    const r = await flow.result;
    expect(codeOf(r)).toBe('AuthFailed');
    expect(!r.ok && r.error.details['reason']).toBe('stateMismatch');
    expect(s.events).toEqual(['started pkce', 'failed AuthFailed stateMismatch']);
  });

  it('a denied consent is AuthFailed (denied); the browser gets a failure page', async () => {
    const s = setup();
    const flow = must(await s.service.start({ providerId: 'fake' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    const page = s.loopback.last.deliver({
      state,
      error: 'access_denied',
      error_description: 'User said no',
    });
    const r = await flow.result;
    expect(codeOf(r)).toBe('AuthFailed');
    expect(!r.ok && r.error.details['reason']).toBe('denied');
    expect((await page).outcome).toBe('failure');
  });

  it('a redirect without a code is ParseError', async () => {
    const s = setup();
    const flow = must(await s.service.start({ providerId: 'fake' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    void s.loopback.last.deliver({ state, code: '' });
    expect(codeOf(await flow.result)).toBe('ParseError');
  });

  it.each([
    [
      {
        status: 400,
        headers: { 'content-type': 'application/json' },
        body: '{"error":"invalid_grant"}',
      },
      'AuthFailed',
    ],
    [
      { status: 200, body: 'error=bad_verification_code&error_description=The+code+is+wrong' },
      'AuthFailed',
    ],
    [{ status: 401, body: '' }, 'ParseError'],
    [
      { status: 401, headers: { 'content-type': 'application/json' }, body: '{"message":"nope"}' },
      'AuthFailed',
    ],
    [{ status: 500, body: 'oops' }, 'Io'],
    [{ status: 429, body: '' }, 'Io'],
    [{ status: 200, headers: { 'content-type': 'text/html' }, body: '<html>' }, 'ParseError'],
    [{ status: 200, headers: { 'content-type': 'application/json' }, body: '[1]' }, 'ParseError'],
    [
      { status: 200, headers: { 'content-type': 'application/json' }, body: '{not json' },
      'ParseError',
    ],
    [
      {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: '{"token_type":"bearer"}',
      },
      'ParseError',
    ],
  ])('token endpoint answer %j -> %s, failure page', async (answer, code) => {
    const s = setup();
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, answer);
    const flow = must(await s.service.start({ providerId: 'fake' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    const page = s.loopback.last.deliver({ state, code: 'fake-code' });
    const r = await flow.result;
    expect(codeOf(r)).toBe(code);
    expect((await page).outcome).toBe('failure');
    if (code === 'Io') expect(!r.ok && r.error.retryable).toBe(true);
  });

  it('a form-encoded token answer (GitHub default) works; the client secret is sent when configured', async () => {
    const s = setup({ clientSecret: true });
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, (req) => {
      expect(bodyOf(req)['client_secret']).toBe('fake-client-secret');
      return { status: 200, body: `access_token=${annToken}&scope=repo&token_type=bearer` };
    });
    const flow = must(await s.service.start({ providerId: 'fake' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    void s.loopback.last.deliver({ state, code: 'c' });
    expect(must(await flow.result).scopes).toEqual(['repo']);
  });

  it('a token the provider refuses fails the flow at account connection', async () => {
    const s = setup();
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, tokenJson('fake-unknown-token'));
    const flow = must(await s.service.start({ providerId: 'fake' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    const page = s.loopback.last.deliver({ state, code: 'c' });
    expect(codeOf(await flow.result)).toBe('AuthFailed');
    expect((await page).outcome).toBe('failure');
    expect(s.tokens.creds.size).toBe(0);
  });

  it('network errors of the token request pass through', async () => {
    const s = setup();
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, { error: 'Io' });
    const flow = must(await s.service.start({ providerId: 'fake' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    void s.loopback.last.deliver({ state, code: 'c' });
    expect(codeOf(await flow.result)).toBe('Io');
  });

  it('cancel() ends the flow with Cancelled and closes the listener', async () => {
    const s = setup();
    const flow = must(await s.service.start({ providerId: 'fake' }));
    expect(s.service.cancel(flow.info.flowId)).toBe(true);
    expect(codeOf(await flow.result)).toBe('Cancelled');
    expect(s.loopback.last.released).toBe(true);
    expect(s.service.cancel(flow.info.flowId)).toBe(false);
    expect(s.events).toEqual(['started pkce', 'failed Cancelled']);
  });

  it('times out with Timeout after the configured time', async () => {
    const s = setup();
    const flow = must(await s.service.start({ providerId: 'fake' }));
    expect(flow.info.expiresAt).toBe(s.clock.now() + 60_000);
    await s.clock.advance(60_000);
    expect(codeOf(await flow.result)).toBe('Timeout');
  });

  it('dispose cancels every running flow', async () => {
    const s = setup();
    const a = must(await s.service.start({ providerId: 'fake' }));
    const b = must(await s.service.start({ providerId: 'fake' }));
    s.service.dispose();
    expect(codeOf(await a.result)).toBe('Cancelled');
    expect(codeOf(await b.result)).toBe('Cancelled');
  });

  it('an unexpected exception inside the flow becomes Internal', async () => {
    const s = setup();
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, tokenJson(annToken));
    const svc = new OAuthService({
      http: s.http,
      clock: s.clock,
      logger: s.logger,
      random: s.random,
      registry: s.registry,
      accounts: { connect: () => Promise.reject(new Error('defect')) },
      clients: () => ({ clientId }),
      loopback: s.loopback,
    });
    const flow = must(await svc.start({ providerId: 'fake' }));
    const state = query(pkceInfo(flow.info).authorizeUrl)['state'] ?? '';
    void s.loopback.last.deliver({ state, code: 'c' });
    expect(codeOf(await flow.result)).toBe('Internal');
    expect(s.logger.messages('error')).toContain('oauth flow failed');
  });

  it('a failing listener and an already aborted signal', async () => {
    const s = setup();
    s.loopback.failListen = AppError.create({
      code: 'Io',
      message: { key: 'k', fallback: 'no port' },
    });
    expect(codeOf(await s.service.start({ providerId: 'fake' }))).toBe('Io');
    expect(s.events).toEqual(['failed Io']);
    const ac = new AbortController();
    ac.abort();
    expect(codeOf(await s.service.start({ providerId: 'fake' }, { signal: ac.signal }))).toBe(
      'Cancelled',
    );
  });

  it('throwing event listeners are logged', async () => {
    const s = setup();
    s.service.events.on('oauth.started', () => {
      throw new Error('ui');
    });
    const flow = must(await s.service.start({ providerId: 'fake' }));
    flow.cancel();
    await flow.result;
    expect(s.logger.messages('error')).toContain('oauth listener failed');
  });
});

describe('OAuthService: flow selection', () => {
  it('Unsupported without endpoints, without a client, or for a flow the provider lacks', async () => {
    expect(codeOf(await setup({ oauth: null }).service.start({ providerId: 'fake' }))).toBe(
      'Unsupported',
    );
    expect(codeOf(await setup({ client: false }).service.start({ providerId: 'fake' }))).toBe(
      'Unsupported',
    );
    expect(
      codeOf(await setup({ loopback: false }).service.start({ providerId: 'fake', flow: 'pkce' })),
    ).toBe('Unsupported');
    const noDevice = setup({ oauth: { ...endpoints, deviceAuthorizationUrl: undefined as never } });
    expect(codeOf(await noDevice.service.start({ providerId: 'fake', flow: 'device' }))).toBe(
      'Unsupported',
    );
    const neither = setup({
      loopback: false,
      oauth: { authorizeUrl: 'https://x/a', tokenUrl: 'https://x/t', scopes: [] },
    });
    expect(codeOf(await neither.service.start({ providerId: 'fake' }))).toBe('Unsupported');
    const noPkce = setup({ oauth: { ...endpoints, pkce: false } });
    noPkce.http.route(
      { method: 'POST', url: endpoints.deviceAuthorizationUrl ?? '' },
      {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ device_code: 'd', user_code: 'U', verification_uri: 'https://v' }),
      },
    );
    expect(must(await noPkce.service.start({ providerId: 'fake' })).info.kind).toBe('device');
  });

  it('NotFound for an unknown provider; InvalidArgument for a self-hosted one without host', async () => {
    const s = setup();
    expect(codeOf(await s.service.start({ providerId: 'nope' }))).toBe('NotFound');
    const f = s.registry.factory('fake');
    if (f === undefined) throw new Error('x');
    s.registry.register({ ...f, id: 'self', defaultHosts: [] });
    expect(codeOf(await s.service.start({ providerId: 'self' }))).toBe('InvalidArgument');
  });

  it('auto without a loopback listener uses the device flow', async () => {
    const s = setup({ loopback: false });
    s.http.route(
      { method: 'POST', url: endpoints.deviceAuthorizationUrl ?? '' },
      {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          device_code: 'fake-dc',
          user_code: 'WDJB-MJHT',
          verification_uri: 'https://fake.example/device',
        }),
      },
    );
    expect(must(await s.service.start({ providerId: 'fake' })).info.kind).toBe('device');
  });
});

describe('OAuthService: device flow (RFC 8628)', () => {
  function deviceSetup(
    polls: readonly ((
      req: HttpRequest,
    ) =>
      | { status: number; headers?: Record<string, string>; body?: string }
      | { error: 'Io' | 'Timeout' })[],
    init: Record<string, unknown> = {},
  ) {
    const s = setup({ loopback: false });
    s.http.route({ method: 'POST', url: endpoints.deviceAuthorizationUrl ?? '' }, (req) => {
      const b = bodyOf(req);
      expect(b).toEqual({ client_id: clientId, scope: 'repo read:user' });
      return {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          device_code: 'fake-device-code',
          user_code: 'WDJB-MJHT',
          verification_uri: 'https://fake.example/device',
          verification_uri_complete: 'https://fake.example/device?code=WDJB-MJHT',
          expires_in: 900,
          interval: 5,
          ...init,
        }),
      };
    });
    let i = 0;
    const pollTimes: number[] = [];
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, (req) => {
      pollTimes.push(s.clock.now());
      expect(bodyOf(req)['grant_type']).toBe('urn:ietf:params:oauth:grant-type:device_code');
      expect(bodyOf(req)['device_code']).toBe('fake-device-code');
      const p = polls[Math.min(i++, polls.length - 1)];
      if (p === undefined) throw new Error('no poll answer');
      return p(req);
    });
    return { ...s, pollTimes };
  }
  const json =
    (o: Record<string, unknown>, status = 200) =>
    () => ({
      status,
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(o),
    });

  it('shows the user code, polls at the interval, honours slow_down, then connects', async () => {
    const s = deviceSetup([
      json({ error: 'authorization_pending' }, 400),
      json({ error: 'slow_down' }, 400),
      json({ error: 'authorization_pending' }),
      json({ access_token: annToken, scope: 'repo' }),
    ]);
    const start = s.clock.now();
    const flow = must(await s.service.start({ providerId: 'fake', flow: 'device' }));
    const info = deviceInfo(flow.info);
    expect(info).toMatchObject({
      userCode: 'WDJB-MJHT',
      verificationUri: 'https://fake.example/device',
      verificationUriComplete: 'https://fake.example/device?code=WDJB-MJHT',
      expiresAt: start + 900_000,
    });
    await s.clock.advance(5000);
    await s.clock.advance(5000);
    await s.clock.advance(10_000);
    await s.clock.advance(10_000);
    const account = must(await flow.result);
    expect(account.login).toBe('ann');
    expect(s.pollTimes.map((t) => t - start)).toEqual([5000, 10_000, 20_000, 30_000]);
    expect(s.events).toEqual(['started device', `completed ${account.id}`]);
  });

  it.each([
    [json({ error: 'access_denied' }, 400), 'AuthFailed'],
    [json({ error: 'expired_token' }, 400), 'Timeout'],
    [json({ error: 'unsupported_grant_type' }, 400), 'AuthFailed'],
    [() => ({ status: 403, body: '' }), 'ParseError'],
  ])('terminal poll answers end the flow (%#) -> %s', async (answer, code) => {
    const s = deviceSetup([answer]);
    const flow = must(await s.service.start({ providerId: 'fake', flow: 'device' }));
    await s.clock.advance(5000);
    expect(codeOf(await flow.result)).toBe(code);
  });

  it('transient poll failures are retried, five in a row give up', async () => {
    const s = deviceSetup([() => ({ status: 503, body: '' }), json({ access_token: annToken })]);
    const flow = must(await s.service.start({ providerId: 'fake', flow: 'device' }));
    await s.clock.advance(5000);
    await s.clock.advance(5000);
    must(await flow.result);

    const t = deviceSetup([() => ({ status: 502, body: '' })]);
    const f2 = must(await t.service.start({ providerId: 'fake', flow: 'device' }));
    for (let i = 0; i < 5; i++) await t.clock.advance(5000);
    expect(codeOf(await f2.result)).toBe('Io');
    expect(t.pollTimes).toHaveLength(5);
  });

  it('a non-retryable network error ends polling', async () => {
    const s = deviceSetup([() => ({ error: 'Timeout' })]);
    const flow = must(await s.service.start({ providerId: 'fake', flow: 'device' }));
    await s.clock.advance(5000);
    expect(codeOf(await flow.result)).toBe('Timeout');
  });

  it('expires after expires_in; defaults apply for missing interval/expiry', async () => {
    const s = deviceSetup([json({ error: 'authorization_pending' })], {
      expires_in: 12,
      interval: undefined,
    });
    const flow = must(await s.service.start({ providerId: 'fake', flow: 'device' }));
    expect(flow.info.expiresAt).toBe(s.clock.now() + 12_000);
    await s.clock.advance(12_000);
    expect(codeOf(await flow.result)).toBe('Timeout');
    expect(s.pollTimes).toHaveLength(2);
  });

  it('an incomplete or refused device authorization fails start()', async () => {
    const s = setup({ loopback: false });
    s.http.route(
      { method: 'POST', url: endpoints.deviceAuthorizationUrl ?? '' },
      json({ user_code: 'X' }),
    );
    expect(codeOf(await s.service.start({ providerId: 'fake' }))).toBe('ParseError');
    const t = setup({ loopback: false });
    t.http.route(
      { method: 'POST', url: endpoints.deviceAuthorizationUrl ?? '' },
      json({ error: 'invalid_client' }, 401),
    );
    expect(codeOf(await t.service.start({ providerId: 'fake' }))).toBe('AuthFailed');
    const u = setup({ loopback: false });
    u.http.route({ method: 'POST', url: endpoints.deviceAuthorizationUrl ?? '' }, { error: 'Io' });
    expect(codeOf(await u.service.start({ providerId: 'fake' }))).toBe('Io');
  });

  it('verification_url (older providers) is accepted', async () => {
    const s = setup({ loopback: false });
    s.http.route(
      { method: 'POST', url: endpoints.deviceAuthorizationUrl ?? '' },
      json({ device_code: 'd', user_code: 'U', verification_url: 'https://v' }),
    );
    expect(
      deviceInfo(must(await s.service.start({ providerId: 'fake' })).info).verificationUri,
    ).toBe('https://v');
  });
});

describe('OAuthService.refresh', () => {
  it('exchanges the refresh token for a new token set', async () => {
    const s = setup({ clientSecret: true });
    s.http.route({ method: 'POST', url: endpoints.tokenUrl }, (req) => {
      expect(bodyOf(req)).toEqual({
        grant_type: 'refresh_token',
        refresh_token: 'fake-refresh-9',
        client_id: clientId,
        client_secret: 'fake-client-secret',
      });
      return tokenJson('fake-token-refreshed', {
        refresh_token: 'fake-refresh-10',
        expires_in: 60,
      });
    });
    const account = must(
      await s.accounts.connect({ providerId: 'fake', token: annToken, scopes: ['repo'] }),
    );
    const t = must(await s.service.refresh(account, secret('fake-refresh-9')));
    expect(t).toEqual({
      accessToken: 'fake-token-refreshed',
      refreshToken: 'fake-refresh-10',
      expiresAt: s.clock.now() + 60_000,
      scopes: ['repo', 'read:user'],
    });
  });

  it('refusals are AuthFailed; unknown providers NotFound; scopes default to the account', async () => {
    const s = setup();
    s.http.route(
      { method: 'POST', url: endpoints.tokenUrl },
      {
        status: 400,
        headers: { 'content-type': 'application/json' },
        body: '{"error":"invalid_grant"}',
      },
    );
    const account = must(
      await s.accounts.connect({ providerId: 'fake', token: annToken, scopes: ['x'] }),
    );
    expect(codeOf(await s.service.refresh(account, secret('fake-r')))).toBe('AuthFailed');
    expect(
      codeOf(await s.service.refresh({ ...account, providerId: 'nope' }, secret('fake-r'))),
    ).toBe('NotFound');
    const t = setup();
    t.http.route(
      { method: 'POST', url: endpoints.tokenUrl },
      {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ access_token: 'fake-a', expires_in: 0 }),
      },
    );
    expect(must(await t.service.refresh(account, secret('fake-r')))).toEqual({
      accessToken: 'fake-a',
      scopes: ['x'],
    });
    const u = setup();
    u.http.route({ method: 'POST', url: endpoints.tokenUrl }, { error: 'Io' });
    expect(codeOf(await u.service.refresh(account, secret('fake-r')))).toBe('Io');
  });

  it('errors never carry the tokens or codes', async () => {
    const s = setup();
    s.http.route(
      { method: 'POST', url: endpoints.tokenUrl },
      {
        status: 400,
        headers: { 'content-type': 'application/json' },
        body: '{"error":"invalid_grant","error_description":"bad fake-refresh-leak"}',
      },
    );
    const account = must(await s.accounts.connect({ providerId: 'fake', token: annToken }));
    const r = await s.service.refresh(account, secret('fake-refresh-leak'));
    expect(JSON.stringify(r)).not.toContain('fake-refresh-leak');
    expect(err(AppError.cancelled()).ok).toBe(false);
    expect(Buffer.from('x').length).toBe(1);
  });
});
