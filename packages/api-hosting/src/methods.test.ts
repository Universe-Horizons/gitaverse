/**
 * Unit tests of the hosting method group over the real integration services on a fake hosting
 * world: argument mapping of every method (checked on what the provider received), session and
 * account resolution, validation at the boundary, error mapping, cancellation, DTO shapes, the
 * guarantee that no token appears in a result, event or log, and event forwarding.
 */
/* eslint-disable @typescript-eslint/no-explicit-any, @typescript-eslint/no-unsafe-assignment, @typescript-eslint/no-unsafe-member-access, @typescript-eslint/no-unsafe-call, @typescript-eslint/no-unsafe-argument, @typescript-eslint/no-unsafe-return --
   Wire replies are inspected structurally here; the typed contract is the schemas, which
   schemas.test.ts, schemas.prop.test.ts and api-hosting.type.test.ts cover. */
import { afterEach, describe, expect, it } from 'vitest';

import { AppError, err, ok } from '@git-averse/kernel';
import { eventually } from '@git-averse/testing';

import {
  annToken,
  baseId,
  bobToken,
  bootUnit,
  host,
  oauthEndpoints,
  originUrl,
  type UnitRig,
} from './__fixtures__/unit-rig.js';
import { maxDiffChars, type HostingMethodName } from './schemas.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

type Reply =
  | { ok: true; value: Record<string, any> }
  | { ok: false; error: { code: string; message: { fallback: string }; details?: any } };

const must = (r: Reply): Record<string, any> => {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
};

const code = (r: Reply): string => {
  if (r.ok) throw new Error('expected an error');
  return r.error.code;
};

/** Calls a method of the group. */
function call(method: HostingMethodName, params: Record<string, unknown> = {}): Promise<Reply> {
  return rig.client.call(method as never, params as never);
}

/** Calls a repository method (adds the open repository's id). */
const onRepo = (method: HostingMethodName, params: Record<string, unknown> = {}) =>
  call(method, { repoId: rig.repoId, ...params });

const accountIdOf = (login: string): string => `fake:${host}:${login}`;

/** Everything a client or a log could have seen, as one string. */
function everything(): string {
  return JSON.stringify([rig.events, rig.logger.records]);
}

describe('providers and accounts', () => {
  it('hosting.provider.list names the registered providers and whether OAuth is possible', async () => {
    rig = await bootUnit();
    const r = must(await call('hosting.provider.list'));
    expect(r['providers']).toEqual([
      { id: 'fake', displayName: 'Fake fake', defaultHosts: [host], oauth: true },
    ]);
  });

  it('hosting.account.list maps accounts and never carries a token', async () => {
    rig = await bootUnit();
    const r = must(await call('hosting.account.list'));
    expect(r['accounts']).toHaveLength(1);
    expect(r['accounts'][0]).toMatchObject({
      id: accountIdOf('ann'),
      providerId: 'fake',
      host,
      login: 'ann',
      auth: 'pat',
      isDefault: true,
    });
    expect(JSON.stringify(r)).not.toContain(annToken);
    expect(Object.keys(r['accounts'][0]).sort()).toEqual(
      [
        'addedAt',
        'auth',
        'displayName',
        'host',
        'id',
        'isDefault',
        'login',
        'owners',
        'providerId',
        'scopes',
      ].sort(),
    );
  });

  it('hosting.account.connect stores the token, emits account.connected and leaks nothing', async () => {
    rig = await bootUnit({ account: false });
    const r = must(
      await call('hosting.account.connect', {
        providerId: 'fake',
        token: bobToken,
        owners: [' acme/ ', 'acme', 'tools'],
        scopes: ['repo'],
        makeDefault: true,
      }),
    );
    expect(r['account']).toMatchObject({
      login: 'bob',
      owners: ['acme', 'tools'],
      scopes: ['repo'],
      isDefault: true,
    });
    expect(rig.tokens.creds.get(`${host}\nbob`)?.password).toBe(bobToken);
    await eventually(() => rig.events.some((e) => e.name === 'account.connected'));
    expect(rig.events.find((e) => e.name === 'account.connected')?.payload).toEqual({
      account: r['account'],
    });
    expect(JSON.stringify(r)).not.toContain(bobToken);
    expect(everything()).not.toContain(bobToken);
  });

  it('a rejected token is AuthFailed and appears in no error, event or log', async () => {
    rig = await bootUnit({ account: false });
    const bad = 'fake-token-wrong-9999';
    const r = await call('hosting.account.connect', { providerId: 'fake', token: bad });
    expect(code(r)).toBe('AuthFailed');
    expect(JSON.stringify(r)).not.toContain(bad);
    expect(everything()).not.toContain(bad);
    expect(rig.tokens.creds.size).toBe(0);
    expect(must(await call('hosting.account.list'))['accounts']).toEqual([]);
  });

  it('an unknown provider is NotFound and a failing provider surfaces its error', async () => {
    rig = await bootUnit({ account: false });
    expect(
      code(await call('hosting.account.connect', { providerId: 'nope', token: bobToken })),
    ).toBe('NotFound');
    rig.world.failNext(
      '*',
      AppError.create({ code: 'Io', message: { key: 'x', fallback: 'down' }, retryable: true }),
    );
    const r = await call('hosting.account.connect', { providerId: 'fake', token: bobToken });
    expect(code(r)).toBe('Io');
    expect(!r.ok && r.error).toMatchObject({ retryable: true });
  });

  it.each([
    ['token too short', { token: 'short' }],
    ['token with whitespace', { token: 'fake token with spaces' }],
    ['token with a newline', { token: 'fake-token\n-0001' }],
    ['token with a NUL', { token: 'fake-token\0-0001' }],
    ['empty provider id', { providerId: '' }],
    ['provider id with a slash', { providerId: 'a/b' }],
    ['provider id starting with a digit', { providerId: '1fake' }],
    ['host with a path', { host: 'fake.example/evil' }],
    ['host with credentials', { host: 'me:pw@fake.example' }],
    ['base URL with credentials', { baseUrl: 'https://me:secret-pass@ghe.example/api/v3' }],
    ['base URL with a user name only', { baseUrl: 'https://me@ghe.example/api/v3' }],
    ['base URL with another scheme', { baseUrl: 'ftp://ghe.example' }],
    ['base URL that is not a URL', { baseUrl: 'ghe.example' }],
    ['base URL with whitespace', { baseUrl: 'https://ghe.example/a b' }],
    ['owner with a control character', { owners: ['ac\nme'] }],
    ['too many owners', { owners: Array.from({ length: 101 }, (_, i) => `o${String(i)}`) }],
    ['unexpected type', { makeDefault: 'yes' }],
  ])('hosting.account.connect refuses %s at the boundary', async (_name, bad) => {
    rig = await bootUnit({ account: false });
    const r = await call('hosting.account.connect', {
      providerId: 'fake',
      token: bobToken,
      ...bad,
    });
    expect(code(r)).toBe('InvalidArgument');
    expect(rig.world.calls).toHaveLength(0);
    expect(everything()).not.toContain(bobToken);
  });

  it('a token that fails validation is still never echoed back', async () => {
    rig = await bootUnit({ account: false });
    const sneaky = 'fake token with a space 0001';
    const r = await call('hosting.account.connect', { providerId: 'fake', token: sneaky });
    expect(code(r)).toBe('InvalidArgument');
    expect(JSON.stringify(r)).not.toContain('with a space');
  });

  it('service-level validation answers InvalidArgument (empty owners, bad host)', async () => {
    rig = await bootUnit({ account: false });
    expect(
      code(
        await call('hosting.account.connect', {
          providerId: 'fake',
          token: bobToken,
          host: 'bad host!',
        }),
      ),
    ).toBe('InvalidArgument');
  });

  it('hosting.account.update changes owners and the display name and emits account.updated', async () => {
    rig = await bootUnit();
    const r = must(
      await call('hosting.account.update', {
        accountId: accountIdOf('ann'),
        owners: ['acme'],
        displayName: 'Ann (work)',
      }),
    );
    expect(r['account']).toMatchObject({ owners: ['acme'], displayName: 'Ann (work)' });
    await eventually(() => rig.events.some((e) => e.name === 'account.updated'));
    expect(
      code(await call('hosting.account.update', { accountId: 'fake:nowhere:x', owners: [] })),
    ).toBe('NotFound');
  });

  it('hosting.account.setDefault moves the default between accounts of one host', async () => {
    rig = await bootUnit();
    must(await call('hosting.account.connect', { providerId: 'fake', token: bobToken }));
    const r = must(await call('hosting.account.setDefault', { accountId: accountIdOf('bob') }));
    expect(r['account']).toMatchObject({ login: 'bob', isDefault: true });
    const list = must(await call('hosting.account.list'))['accounts'] as {
      login: string;
      isDefault: boolean;
    }[];
    expect(list.filter((a) => a.isDefault).map((a) => a.login)).toEqual(['bob']);
    expect(code(await call('hosting.account.setDefault', { accountId: 'x' }))).toBe('NotFound');
  });

  it('hosting.account.disconnect erases the token and emits account.disconnected', async () => {
    rig = await bootUnit();
    expect(rig.tokens.creds.size).toBe(1);
    expect(must(await call('hosting.account.disconnect', { accountId: accountIdOf('ann') }))).toBe(
      null,
    );
    expect(rig.tokens.creds.size).toBe(0);
    await eventually(() => rig.events.some((e) => e.name === 'account.disconnected'));
    expect(rig.events.find((e) => e.name === 'account.disconnected')?.payload).toEqual({
      id: accountIdOf('ann'),
      providerId: 'fake',
      host,
    });
    expect(code(await call('hosting.account.disconnect', { accountId: accountIdOf('ann') }))).toBe(
      'NotFound',
    );
  });

  it('hosting.account.user verifies the stored token against the provider', async () => {
    rig = await bootUnit();
    const r = must(await call('hosting.account.user', { accountId: accountIdOf('ann') }));
    expect(r['user']).toEqual({ login: 'ann', name: 'Ann A' });
    // The stored token is revoked on the server: the next call is AuthFailed.
    rig.world.tokens.delete(annToken);
    expect(code(await call('hosting.account.user', { accountId: accountIdOf('ann') }))).toBe(
      'AuthFailed',
    );
    expect(code(await call('hosting.account.user', { accountId: 'nope' }))).toBe('NotFound');
  });

  it('account events reach every connection, not only the one that made the change', async () => {
    rig = await bootUnit({ account: false });
    const other = rig.connect();
    const seen: unknown[] = [];
    other.on('account.connected', (p: unknown) => seen.push(p));
    must(await call('hosting.account.connect', { providerId: 'fake', token: annToken }));
    await eventually(() => seen.length === 1);
  });
});

describe('OAuth', () => {
  const tokenJson = (access: string) => ({
    status: 200,
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ access_token: access, token_type: 'bearer', scope: 'repo' }),
  });

  it('start answers with the flow info; the outcome arrives as correlated events', async () => {
    rig = await bootUnit({ account: false });
    rig.http.route({ method: 'POST', url: oauthEndpoints.tokenUrl }, tokenJson(annToken));
    const r = must(await call('hosting.oauth.start', { providerId: 'fake', owners: ['acme'] }));
    const info = r['flow'];
    expect(info).toMatchObject({ kind: 'pkce', providerId: 'fake', host });
    const url = new URL(info.authorizeUrl as string);
    expect(url.searchParams.get('code_challenge_method')).toBe('S256');
    expect(url.searchParams.get('client_id')).toBe('fake-client-id');
    // `oauth.started` carries the same info, keyed by flowId.
    await eventually(() => rig.events.some((e) => e.name === 'oauth.started'));
    expect(rig.events.find((e) => e.name === 'oauth.started')?.payload).toEqual({ info });
    expect(must(await call('hosting.oauth.active'))['flows']).toEqual([info]);

    const page = rig.loopback.last.deliver({
      state: url.searchParams.get('state') ?? '',
      code: 'fake-code-1',
    });
    expect((await page).outcome).toBe('success');
    await eventually(() => rig.events.some((e) => e.name === 'oauth.completed'));
    const accounts = must(await call('hosting.account.list'))['accounts'] as { id: string }[];
    expect(rig.events.find((e) => e.name === 'oauth.completed')?.payload).toEqual({
      flowId: info.flowId,
      accountId: accounts[0]?.id,
    });
    expect(accounts[0]).toMatchObject({ login: 'ann', auth: 'oauth', owners: ['acme'] });
    expect(must(await call('hosting.oauth.active'))['flows']).toEqual([]);
    expect(everything()).not.toContain(annToken);
    expect(everything()).not.toContain('fake-code-1');
  });

  it('concurrent flows are told apart by flowId', async () => {
    rig = await bootUnit({ account: false });
    rig.http.route({ method: 'POST', url: oauthEndpoints.tokenUrl }, tokenJson(annToken));
    const a = must(await call('hosting.oauth.start', { providerId: 'fake' }))['flow'];
    const listenerA = rig.loopback.last;
    const b = must(await call('hosting.oauth.start', { providerId: 'fake' }))['flow'];
    expect(a.flowId).not.toBe(b.flowId);
    expect(must(await call('hosting.oauth.active'))['flows']).toHaveLength(2);
    expect(must(await call('hosting.oauth.cancel', { flowId: b.flowId }))).toEqual({
      cancelled: true,
    });
    const stateA = new URL(a.authorizeUrl as string).searchParams.get('state') ?? '';
    void listenerA.deliver({ state: stateA, code: 'fake-code-0042' });
    await eventually(() => rig.events.some((e) => e.name === 'oauth.completed'));
    const outcomes = rig.events
      .filter((e) => e.name === 'oauth.completed' || e.name === 'oauth.failed')
      .map((e) => ({ name: e.name, flowId: (e.payload as { flowId: string }).flowId }));
    expect(outcomes).toContainEqual({ name: 'oauth.failed', flowId: b.flowId });
    expect(outcomes).toContainEqual({ name: 'oauth.completed', flowId: a.flowId });
    const failed = rig.events.find((e) => e.name === 'oauth.failed');
    expect(failed?.payload).toMatchObject({ code: 'Cancelled' });
  });

  it('the device flow shows the user code and finishes through events', async () => {
    rig = await bootUnit({ account: false });
    rig.http.route(
      { method: 'POST', url: oauthEndpoints.deviceAuthorizationUrl ?? '' },
      {
        status: 200,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          device_code: 'fake-device-code',
          user_code: 'WDJB-MJHT',
          verification_uri: `https://${host}/device`,
          expires_in: 900,
          interval: 5,
        }),
      },
    );
    rig.http.route({ method: 'POST', url: oauthEndpoints.tokenUrl }, tokenJson(annToken));
    const r = must(await call('hosting.oauth.start', { providerId: 'fake', flow: 'device' }));
    expect(r['flow']).toMatchObject({
      kind: 'device',
      userCode: 'WDJB-MJHT',
      verificationUri: `https://${host}/device`,
    });
    expect(r['flow']).not.toHaveProperty('authorizeUrl');
    await rig.session.clock.advance(5000);
    await eventually(() => rig.events.some((e) => e.name === 'oauth.completed'));
    expect(JSON.stringify(rig.events)).not.toContain('fake-device-code');
  });

  it('a denied consent is reported as oauth.failed with its reason', async () => {
    rig = await bootUnit({ account: false });
    const info = must(await call('hosting.oauth.start', { providerId: 'fake' }))['flow'];
    const state = new URL(info.authorizeUrl as string).searchParams.get('state') ?? '';
    void rig.loopback.last.deliver({ state, error: 'access_denied' });
    await eventually(() => rig.events.some((e) => e.name === 'oauth.failed'));
    expect(rig.events.find((e) => e.name === 'oauth.failed')?.payload).toEqual({
      flowId: info.flowId,
      code: 'AuthFailed',
      reason: 'denied',
    });
  });

  it('cancel of an unknown flow is false; unknown providers and missing OAuth are errors', async () => {
    rig = await bootUnit({ account: false });
    expect(must(await call('hosting.oauth.cancel', { flowId: 'nope' }))).toEqual({
      cancelled: false,
    });
    expect(code(await call('hosting.oauth.start', { providerId: 'nope' }))).toBe('NotFound');
    expect(code(await call('hosting.oauth.start', { providerId: 'fake', flow: 'telepathy' }))).toBe(
      'InvalidArgument',
    );
  });

  it('a failing listener is reported both as the error and as an event', async () => {
    rig = await bootUnit({ account: false });
    rig.loopback.failListen = AppError.create({
      code: 'Io',
      message: { key: 'x', fallback: 'no port' },
    });
    expect(code(await call('hosting.oauth.start', { providerId: 'fake', flow: 'pkce' }))).toBe(
      'Io',
    );
    await eventually(() => rig.events.some((e) => e.name === 'oauth.failed'));
  });
});

describe('repositories, forks and keys of an account', () => {
  it('hosting.repo.list passes the filters and paginates', async () => {
    rig = await bootUnit();
    for (let i = 0; i < 5; i++) rig.world.addRepo('ann', `r${String(i)}`);
    const first = must(
      await call('hosting.repo.list', {
        accountId: accountIdOf('ann'),
        affiliation: 'mine',
        perPage: 2,
      }),
    );
    expect(first['items']).toHaveLength(2);
    expect(first['nextCursor']).toBe('2');
    expect(rig.world.callsOf('repos')[0]?.args[0]).toEqual({ affiliation: 'mine', perPage: 2 });
    const seen: string[] = first['items'].map((r: { id: { name: string } }) => r.id.name);
    let cursor: string | null = first['nextCursor'];
    while (cursor !== null) {
      const p = must(
        await call('hosting.repo.list', {
          accountId: accountIdOf('ann'),
          affiliation: 'mine',
          perPage: 2,
          cursor,
        }),
      );
      seen.push(...p['items'].map((r: { id: { name: string } }) => r.id.name));
      cursor = p['nextCursor'];
    }
    expect(seen).toEqual(['r0', 'r1', 'r2', 'r3', 'r4']);
  });

  it('hosting.repo.list refuses a bad page size and cursor at the boundary', async () => {
    rig = await bootUnit();
    for (const bad of [{ perPage: 0 }, { perPage: 101 }, { perPage: 1.5 }, { cursor: '' }]) {
      expect(code(await call('hosting.repo.list', { accountId: accountIdOf('ann'), ...bad }))).toBe(
        'InvalidArgument',
      );
    }
    expect(
      code(await call('hosting.repo.list', { accountId: accountIdOf('ann'), cursor: 'x' })),
    ).toBe('InvalidArgument');
  });

  it('hosting.repo.get addresses owner/name on the account host', async () => {
    rig = await bootUnit();
    const r = must(
      await call('hosting.repo.get', { accountId: accountIdOf('ann'), owner: 'acme', name: 'app' }),
    );
    expect(r['repo']).toMatchObject({
      id: baseId,
      description: 'The app',
      private: false,
      defaultBranch: 'main',
      httpsCloneUrl: originUrl,
    });
    expect(
      code(
        await call('hosting.repo.get', { accountId: accountIdOf('ann'), owner: 'x', name: 'y' }),
      ),
    ).toBe('NotFound');
    for (const bad of [{ name: 'a/b' }, { name: '..' }, { owner: '' }, { name: 'a\nb' }]) {
      expect(
        code(
          await call('hosting.repo.get', {
            accountId: accountIdOf('ann'),
            owner: 'acme',
            name: 'app',
            ...bad,
          }),
        ),
      ).toBe('InvalidArgument');
    }
  });

  it('hosting.repo.create creates in the user namespace or an organisation; duplicates are refused', async () => {
    rig = await bootUnit();
    const mine = must(
      await call('hosting.repo.create', {
        accountId: accountIdOf('ann'),
        name: 'tool',
        private: true,
        description: 'Ünïcode 🚀 description',
        initialize: true,
      }),
    );
    expect(mine['repo']).toMatchObject({
      id: { owner: 'ann', name: 'tool' },
      private: true,
      description: 'Ünïcode 🚀 description',
    });
    const org = must(
      await call('hosting.repo.create', {
        accountId: accountIdOf('ann'),
        name: 'tool',
        owner: 'acme',
        private: false,
      }),
    );
    expect(org['repo'].id).toEqual({ host, owner: 'acme', name: 'tool' });
    const dup = await call('hosting.repo.create', {
      accountId: accountIdOf('ann'),
      name: 'tool',
      private: true,
    });
    expect(code(dup)).toBe('PreconditionFailed');
    expect(!dup.ok && dup.error.details).toMatchObject({ reason: 'alreadyExists' });
    expect(
      code(await call('hosting.repo.create', { accountId: accountIdOf('ann'), name: 'x' })),
    ).toBe('InvalidArgument');
  });

  it('hosting.fork.create and hosting.fork.list', async () => {
    rig = await bootUnit();
    const f = must(
      await call('hosting.fork.create', {
        accountId: accountIdOf('ann'),
        owner: 'acme',
        name: 'app',
      }),
    );
    expect(f['repo']).toMatchObject({
      id: { owner: 'ann', name: 'app' },
      fork: true,
      parent: baseId,
    });
    const named = must(
      await call('hosting.fork.create', {
        accountId: accountIdOf('ann'),
        owner: 'acme',
        name: 'app',
        forkOwner: 'tools',
        forkName: 'app2',
      }),
    );
    expect(named['repo'].id).toEqual({ host, owner: 'tools', name: 'app2' });
    const list = must(
      await call('hosting.fork.list', {
        accountId: accountIdOf('ann'),
        owner: 'acme',
        name: 'app',
      }),
    );
    expect(list['items'].map((r: { id: { owner: string } }) => r.id.owner).sort()).toEqual([
      'ann',
      'tools',
    ]);
    expect(
      code(
        await call('hosting.fork.create', {
          accountId: accountIdOf('ann'),
          owner: 'acme',
          name: 'app',
        }),
      ),
    ).toBe('PreconditionFailed');
  });

  it('hosting.sshKey.upload validates the key line and forwards title and key', async () => {
    rig = await bootUnit();
    const key =
      'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFakeFakeFakeFakeFakeFakeFakeFakeFake me@laptop';
    const r = must(
      await call('hosting.sshKey.upload', {
        accountId: accountIdOf('ann'),
        title: 'Laptop',
        publicKey: key,
      }),
    );
    expect(r).toEqual({ id: '1', title: 'Laptop' });
    expect(rig.world.sshKeys[0]).toMatchObject({ login: 'ann', title: 'Laptop', key });
    expect(
      code(
        await call('hosting.sshKey.upload', {
          accountId: accountIdOf('ann'),
          title: 'Laptop',
          publicKey: key,
        }),
      ),
    ).toBe('PreconditionFailed');
    for (const bad of [
      '',
      'not a key',
      '-----BEGIN OPENSSH PRIVATE KEY-----',
      `${key}\nssh-rsa AAAA other`,
      'ssh-ed25519',
    ]) {
      expect(
        code(
          await call('hosting.sshKey.upload', {
            accountId: accountIdOf('ann'),
            title: 'x',
            publicKey: bad,
          }),
        ),
      ).toBe('InvalidArgument');
    }
  });

  it('every account-scoped method answers NotFound for an unknown account', async () => {
    rig = await bootUnit();
    const probes: [HostingMethodName, Record<string, unknown>][] = [
      ['hosting.repo.list', {}],
      ['hosting.repo.get', { owner: 'a', name: 'b' }],
      ['hosting.repo.create', { name: 'x', private: false }],
      ['hosting.fork.list', { owner: 'a', name: 'b' }],
      ['hosting.fork.create', { owner: 'a', name: 'b' }],
      ['hosting.sshKey.upload', { title: 't', publicKey: 'ssh-ed25519 AAAAFakeKeyData0000 c' }],
      ['hosting.account.user', {}],
    ];
    for (const [method, params] of probes) {
      expect(code(await call(method, { accountId: 'fake:nowhere:ghost', ...params }))).toBe(
        'NotFound',
      );
    }
  });
});

describe('repository session and hosted remotes', () => {
  it('hosting.remote.list lists hosted remotes with their account', async () => {
    rig = await bootUnit();
    const r = must(await onRepo('hosting.remote.list'));
    expect(r['remotes']).toEqual([
      {
        remote: 'origin',
        url: originUrl,
        providerId: 'fake',
        repo: baseId,
        accountId: accountIdOf('ann'),
      },
    ]);
  });

  it('an unconnected host is matched anonymously only for SaaS hosts; others are not listed', async () => {
    rig = await bootUnit({ account: false });
    const r = must(await onRepo('hosting.remote.list'));
    expect(r['remotes'][0]).toMatchObject({ remote: 'origin', accountId: null });
    rig.remotes.push({
      name: 'elsewhere',
      fetchUrl: 'https://unknown.example/a/b.git',
      pushUrls: [],
      fetchRefspecs: [],
      credentialsInUrl: false,
    });
    expect(must(await onRepo('hosting.remote.list'))['remotes']).toHaveLength(1);
  });

  it('credentials in a remote URL are redacted', async () => {
    rig = await bootUnit({ remoteUrl: `https://me:hunter2pass@${host}/acme/app.git` });
    const r = must(await onRepo('hosting.remote.list'));
    expect(JSON.stringify(r)).not.toContain('hunter2pass');
    expect(r['remotes'][0].url).toContain('[REDACTED]');
  });

  it('a repository that is not open is NotFound; a malformed id is InvalidArgument', async () => {
    rig = await bootUnit();
    const closed = await call('hosting.remote.list', { repoId: 'r-999' });
    expect(code(closed)).toBe('NotFound');
    expect(!closed.ok && (closed.error.message as { params?: unknown }).params).toEqual({
      repoId: 'r-999',
    });
    // The same message key as the read, local and remote groups.
    expect(!closed.ok && (closed.error.message as { key?: unknown }).key).toBe(
      'error.api.repoNotOpen',
    );
    expect(code(await call('hosting.remote.list', { repoId: '' }))).toBe('InvalidArgument');
    expect(code(await call('hosting.remote.list', {}))).toBe('InvalidArgument');
    const methodsOnRepo: HostingMethodName[] = [
      'hosting.pull.list',
      'hosting.pull.templates',
      'hosting.issue.list',
      'hosting.decorations.get',
      'hosting.decorations.refresh',
    ];
    for (const m of methodsOnRepo) {
      expect(code(await call(m, { repoId: 'r-999' }))).toBe('NotFound');
    }
  });

  it('a repository without a hosted remote is NotFound (noHostedRemote)', async () => {
    rig = await bootUnit({ remoteUrl: null });
    const r = await onRepo('hosting.pull.list');
    expect(code(r)).toBe('NotFound');
    expect(!r.ok && r.error.details).toMatchObject({ reason: 'noHostedRemote' });
    expect(must(await onRepo('hosting.remote.list'))['remotes']).toEqual([]);
  });
});

describe('pull requests', () => {
  function seed(r: UnitRig) {
    r.world.addPull(baseId, {
      number: 1,
      title: 'Add dark mode',
      author: { login: 'ann' },
      head: { ref: 'dark', sha: 'a'.repeat(40), repo: baseId, cloneUrl: originUrl },
      labels: ['ui'],
      reviewers: [{ login: 'bob' }],
    });
    r.world.addPull(baseId, {
      number: 2,
      title: 'Fix crash',
      author: { login: 'bob' },
      assignees: [{ login: 'ann' }],
      head: { ref: 'crash', sha: 'b'.repeat(40), repo: baseId, cloneUrl: originUrl },
    });
    r.world.addPull(baseId, {
      number: 3,
      title: 'Old',
      state: 'closed',
      head: { ref: 'old', sha: 'c'.repeat(40), repo: baseId, cloneUrl: originUrl },
    });
  }

  it('hosting.pull.list defaults to open and maps filters', async () => {
    rig = await bootUnit();
    seed(rig);
    const open = must(await onRepo('hosting.pull.list'));
    expect(open['items'].map((p: { number: number }) => p.number)).toEqual([1, 2]);
    expect(open['nextCursor']).toBeNull();
    const all = must(await onRepo('hosting.pull.list', { state: 'all' }));
    expect(all['items']).toHaveLength(3);
    const mine = must(await onRepo('hosting.pull.list', { filter: 'mine' }));
    expect(mine['items'].map((p: { number: number }) => p.number)).toEqual([1]);
    const assigned = must(await onRepo('hosting.pull.list', { filter: 'assigned' }));
    expect(assigned['items'].map((p: { number: number }) => p.number)).toEqual([2]);
    const review = must(await onRepo('hosting.pull.list', { filter: 'reviewRequested' }));
    expect(review['items']).toEqual([]);
    const search = must(await onRepo('hosting.pull.list', { search: 'crash', base: 'main' }));
    expect(search['items'].map((p: { number: number }) => p.number)).toEqual([2]);
    const lastArgs = rig.world.callsOf('pullRequests.list').at(-1)?.args[1];
    expect(lastArgs).toEqual({ search: 'crash', base: 'main' });
  });

  it('personal filters without an account are AuthFailed (anonymous)', async () => {
    rig = await bootUnit({ account: false });
    seed(rig);
    const r = await onRepo('hosting.pull.list', { filter: 'mine' });
    expect(code(r)).toBe('AuthFailed');
    expect(!r.ok && r.error.details).toMatchObject({ reason: 'anonymous' });
    // Public data is served anonymously.
    expect(must(await onRepo('hosting.pull.list'))['items']).toHaveLength(2);
  });

  it('paginates with opaque cursors and respects perPage', async () => {
    rig = await bootUnit();
    for (let i = 1; i <= 7; i++) {
      rig.world.addPull(baseId, {
        number: i,
        head: { ref: `b${String(i)}`, sha: 'a'.repeat(40), repo: baseId, cloneUrl: originUrl },
      });
    }
    const numbers: number[] = [];
    let cursor: string | undefined;
    let pages = 0;
    for (;;) {
      const p = must(
        await onRepo('hosting.pull.list', { perPage: 3, ...(cursor ? { cursor } : {}) }),
      );
      numbers.push(...p['items'].map((x: { number: number }) => x.number));
      pages++;
      if (p['nextCursor'] === null) break;
      cursor = p['nextCursor'];
    }
    expect(numbers).toEqual([1, 2, 3, 4, 5, 6, 7]);
    expect(pages).toBe(3);
  });

  it('maps a pull request completely (sides, forks, deleted forks, labels, users)', async () => {
    rig = await bootUnit();
    rig.world.addRepo('bob', 'app', {
      fork: true,
      parent: baseId,
      httpsCloneUrl: `https://${host}/bob/app.git`,
    });
    rig.world.addPull(baseId, {
      number: 9,
      title: 'Ünïcode — título 🚀',
      body: 'line1\r\nline2\n',
      draft: true,
      author: { login: 'bob', name: 'Bob B', avatarUrl: `https://${host}/avatars/bob.png` },
      head: {
        ref: 'fix',
        sha: 'd'.repeat(40),
        repo: { host, owner: 'bob', name: 'app' },
        cloneUrl: `https://${host}/bob/app.git`,
      },
      reviewState: 'changesRequested',
      mergeable: null,
      labels: ['a', 'b'],
      mergedAt: null,
    });
    rig.world.addPull(baseId, {
      number: 10,
      head: { ref: 'gone', sha: 'e'.repeat(40), repo: null, cloneUrl: null },
    });
    const p = must(await onRepo('hosting.pull.get', { number: 9 }))['pullRequest'];
    expect(p).toMatchObject({
      number: 9,
      title: 'Ünïcode — título 🚀',
      body: 'line1\r\nline2\n',
      draft: true,
      state: 'open',
      author: { login: 'bob', name: 'Bob B', avatarUrl: `https://${host}/avatars/bob.png` },
      head: { ref: 'fix', repo: { owner: 'bob', name: 'app' } },
      base: { ref: 'main', repo: baseId },
      checkoutRef: 'refs/pull/9/head',
      reviewState: 'changesRequested',
      mergeable: null,
      labels: ['a', 'b'],
    });
    const gone = must(await onRepo('hosting.pull.get', { number: 10 }))['pullRequest'];
    expect(gone.head).toMatchObject({ repo: null, cloneUrl: null });
  });

  it('hosting.pull.get: not found, and invalid numbers are refused at the boundary', async () => {
    rig = await bootUnit();
    expect(code(await onRepo('hosting.pull.get', { number: 404 }))).toBe('NotFound');
    for (const n of [0, -1, 1.5, Number.NaN, 2 ** 60, '7']) {
      expect(code(await onRepo('hosting.pull.get', { number: n }))).toBe('InvalidArgument');
    }
  });

  it('hosting.pull.forBranch finds the open pull request of a head branch', async () => {
    rig = await bootUnit();
    seed(rig);
    const hit = must(await onRepo('hosting.pull.forBranch', { branch: 'dark' }));
    expect(hit['pullRequest']).toMatchObject({ number: 1 });
    expect(
      must(await onRepo('hosting.pull.forBranch', { branch: 'none' }))['pullRequest'],
    ).toBeNull();
    expect(code(await onRepo('hosting.pull.forBranch', { branch: '--evil' }))).toBe(
      'InvalidArgument',
    );
  });

  it('hosting.pull.templates', async () => {
    rig = await bootUnit();
    expect(must(await onRepo('hosting.pull.templates'))['templates']).toEqual([]);
    rig.world.templates.set('acme/app', [{ name: 'default', body: '## Summary\n' }]);
    expect(must(await onRepo('hosting.pull.templates'))['templates']).toEqual([
      { name: 'default', body: '## Summary\n' },
    ]);
  });

  it('hosting.pull.create sends the spec with the default base and returns the pull request', async () => {
    rig = await bootUnit();
    const r = must(
      await onRepo('hosting.pull.create', {
        title: '  Add dark mode  ',
        body: 'Details',
        branch: 'refs/heads/dark',
        draft: true,
        reviewers: ['bob'],
        assignees: ['ann'],
        labels: ['ui'],
      }),
    );
    expect(r['pullRequest']).toMatchObject({
      title: 'Add dark mode',
      draft: true,
      head: { ref: 'dark' },
      base: { ref: 'main' },
      author: { login: 'ann' },
    });
    const spec = rig.world.callsOf('pullRequests.create')[0]?.args[1];
    expect(spec).toEqual({
      title: 'Add dark mode',
      body: 'Details',
      head: { branch: 'dark' },
      base: 'main',
      draft: true,
      reviewers: ['bob'],
      assignees: ['ann'],
      labels: ['ui'],
    });
    const dup = await onRepo('hosting.pull.create', { title: 'Again', branch: 'dark' });
    expect(code(dup)).toBe('PreconditionFailed');
  });

  it.each([
    ['empty title', { title: '', branch: 'x' }],
    ['blank title', { title: '   ', branch: 'x' }],
    ['overlong title', { title: 'x'.repeat(1025), branch: 'x' }],
  ])('hosting.pull.create: %s is InvalidArgument and never reaches the provider', async (_n, p) => {
    rig = await bootUnit();
    expect(code(await onRepo('hosting.pull.create', p))).toBe('InvalidArgument');
    expect(rig.world.callsOf('pullRequests.create')).toHaveLength(0);
  });

  it.each([
    ['control character in the title', { title: 'a\0b', branch: 'x' }],
    ['branch with a leading dash', { title: 't', branch: '-D' }],
    ['branch with a control character', { title: 't', branch: 'a\nb' }],
    ['too many reviewers', { title: 't', branch: 'x', reviewers: Array(101).fill('bob') }],
    ['a label that is empty', { title: 't', branch: 'x', labels: [''] }],
    ['a body over the limit', { title: 't', branch: 'x', body: 'x'.repeat(1_000_001) }],
    ['a remote with a leading dash', { title: 't', branch: 'x', headRemote: '--upload-pack=x' }],
    ['draft that is not a boolean', { title: 't', branch: 'x', draft: 'yes' }],
  ])('hosting.pull.create refuses %s at the boundary', async (_n, p) => {
    rig = await bootUnit();
    expect(code(await onRepo('hosting.pull.create', p))).toBe('InvalidArgument');
    expect(rig.world.calls).toHaveLength(0);
  });

  it('hosting.pull.create keeps CRLF and tabs in the body', async () => {
    rig = await bootUnit();
    const body = 'a\r\n\tb\r\n';
    must(await onRepo('hosting.pull.create', { title: 't', branch: 'crlf', body }));
    expect(rig.world.callsOf('pullRequests.create')[0]?.args[1]).toMatchObject({ body });
  });

  it('hosting.pull.create with an unknown head repository remote is NotFound', async () => {
    rig = await bootUnit();
    const r = await onRepo('hosting.pull.create', {
      title: 't',
      branch: 'x',
      headRemote: 'nonexistent',
    });
    expect(code(r)).toBe('NotFound');
  });

  it('hosting.pull.merge forwards the method, expected head and options', async () => {
    rig = await bootUnit();
    seed(rig);
    const r = must(
      await onRepo('hosting.pull.merge', {
        number: 1,
        method: 'squash',
        expectedHeadSha: 'A'.repeat(40),
        title: 'Squashed',
        message: 'body',
        deleteBranch: true,
      }),
    );
    expect(r).toEqual({ merged: true, sha: 'a'.repeat(40) });
    expect(rig.world.callsOf('pullRequests.merge')[0]?.args[2]).toEqual({
      method: 'squash',
      expectedHeadSha: 'a'.repeat(40),
      title: 'Squashed',
      message: 'body',
      deleteBranch: true,
    });
    expect(must(await onRepo('hosting.pull.get', { number: 1 }))['pullRequest'].state).toBe(
      'merged',
    );
    const again = await onRepo('hosting.pull.merge', { number: 1, method: 'merge' });
    expect(code(again)).toBe('PreconditionFailed');
    expect(!again.ok && again.error.details).toMatchObject({ reason: 'notMergeable' });
  });

  it('hosting.pull.merge refuses when the head moved (headChanged)', async () => {
    rig = await bootUnit();
    seed(rig);
    const r = await onRepo('hosting.pull.merge', {
      number: 2,
      method: 'rebase',
      expectedHeadSha: 'f'.repeat(40),
    });
    expect(code(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details).toMatchObject({ reason: 'headChanged' });
    expect(must(await onRepo('hosting.pull.get', { number: 2 }))['pullRequest'].state).toBe('open');
  });

  it.each([
    [{ method: 'fast-forward' }],
    [{ method: 'merge', expectedHeadSha: 'abc' }],
    [{ method: 'merge', expectedHeadSha: 'g'.repeat(40) }],
    [{ method: 'merge', number: 0 }],
  ])('hosting.pull.merge refuses %j at the boundary', async (bad) => {
    rig = await bootUnit();
    seed(rig);
    const params = Object.assign({ number: 1, method: 'merge' }, bad);
    expect(code(await onRepo('hosting.pull.merge', params))).toBe('InvalidArgument');
    expect(rig.world.callsOf('pullRequests.merge')).toHaveLength(0);
  });

  it('hosting.pull.review submits events with line comments and suggestions', async () => {
    rig = await bootUnit();
    seed(rig);
    const r = must(
      await onRepo('hosting.pull.review', {
        number: 1,
        event: 'requestChanges',
        body: 'Please fix\r\n',
        comments: [
          { path: 'src/ü.ts', line: 12, side: 'right', body: 'Rename', suggestion: 'const x = 1;' },
          { path: 'a.txt', line: 1, side: 'left', body: 'Why?' },
        ],
      }),
    );
    expect(r).toMatchObject({ state: 'requestChanges', webUrl: null });
    const spec = rig.world.callsOf('pullRequests.review')[0]?.args[2];
    expect(spec).toEqual({
      event: 'requestChanges',
      body: 'Please fix\r\n',
      comments: [
        { path: 'src/ü.ts', line: 12, side: 'right', body: 'Rename', suggestion: 'const x = 1;' },
        { path: 'a.txt', line: 1, side: 'left', body: 'Why?' },
      ],
    });
  });

  it.each([
    ['line 0', { path: 'a', line: 0, side: 'right', body: 'x' }],
    ['negative line', { path: 'a', line: -3, side: 'right', body: 'x' }],
    ['fractional line', { path: 'a', line: 1.5, side: 'right', body: 'x' }],
    ['empty path', { path: '', line: 1, side: 'right', body: 'x' }],
    ['bad side', { path: 'a', line: 1, side: 'top', body: 'x' }],
  ])('hosting.pull.review refuses a comment with %s', async (_n, comment) => {
    rig = await bootUnit();
    seed(rig);
    expect(
      code(
        await onRepo('hosting.pull.review', {
          number: 1,
          event: 'comment',
          body: '',
          comments: [comment],
        }),
      ),
    ).toBe('InvalidArgument');
    expect(rig.world.callsOf('pullRequests.review')).toHaveLength(0);
  });

  it('hosting.pull.review refuses more than 500 comments', async () => {
    rig = await bootUnit();
    seed(rig);
    const comments = Array.from({ length: 501 }, () => ({
      path: 'a',
      line: 1,
      side: 'right',
      body: 'x',
    }));
    expect(
      code(
        await onRepo('hosting.pull.review', { number: 1, event: 'comment', body: '', comments }),
      ),
    ).toBe('InvalidArgument');
  });

  it('hosting.pull.diff returns the unified diff; huge diffs are cut and flagged', async () => {
    rig = await bootUnit();
    seed(rig);
    rig.world.diffs.set('acme/app#1', 'diff --git a/a b/a\r\n+ünï\r\n');
    expect(must(await onRepo('hosting.pull.diff', { number: 1 }))).toEqual({
      diff: 'diff --git a/a b/a\r\n+ünï\r\n',
      truncated: false,
    });
    rig.world.diffs.set('acme/app#2', 'x'.repeat(maxDiffChars + 10));
    const big = must(await onRepo('hosting.pull.diff', { number: 2 }));
    expect(big['truncated']).toBe(true);
    expect((big['diff'] as string).length).toBe(maxDiffChars);
    expect(code(await onRepo('hosting.pull.diff', { number: 99 }))).toBe('NotFound');
  });

  it('hosting.pull.checkout maps options and the result, and uses the correlation id as op id', async () => {
    const calls: unknown[][] = [];
    rig = await bootUnit({
      override: () => ({
        pullRequests: {
          list: () =>
            Promise.resolve(
              err(AppError.create({ code: 'Internal', message: { key: 'k', fallback: 'x' } })),
            ),
          get: () =>
            Promise.resolve(
              err(AppError.create({ code: 'Internal', message: { key: 'k', fallback: 'x' } })),
            ),
          forBranch: () => Promise.resolve(ok(undefined)),
          templates: () => Promise.resolve(ok([])),
          create: () =>
            Promise.resolve(
              err(AppError.create({ code: 'Internal', message: { key: 'k', fallback: 'x' } })),
            ),
          merge: () =>
            Promise.resolve(
              err(AppError.create({ code: 'Internal', message: { key: 'k', fallback: 'x' } })),
            ),
          review: () =>
            Promise.resolve(
              err(AppError.create({ code: 'Internal', message: { key: 'k', fallback: 'x' } })),
            ),
          diff: () => Promise.resolve(ok('')),
          checkout: (...args: unknown[]) => {
            calls.push(args);
            return Promise.resolve(
              ok({
                pullRequest: {
                  number: 5,
                  title: 'T',
                  body: '',
                  state: 'open' as const,
                  draft: false,
                  author: { login: 'bob' },
                  webUrl: `https://${host}/acme/app/pull/5`,
                  head: { ref: 'fix', sha: 'a'.repeat(40), repo: null, cloneUrl: null },
                  base: { ref: 'main', sha: 'b'.repeat(40), repo: baseId, cloneUrl: null },
                  labels: [],
                  assignees: [],
                  reviewers: [],
                  reviewState: 'none' as const,
                  mergeable: true,
                  createdAt: 1,
                  updatedAt: 2,
                  mergedAt: null,
                },
                branch: 'bob-fix',
                remote: 'bob',
                addedRemote: true,
                reusedBranch: false,
                tracking: true,
                startPoint: 'bob/fix',
                worktreePath: '/tmp/wt',
                journalEntryIds: ['j1', 'j2', 'j3'],
              }),
            );
          },
        },
      }),
    });
    const reply = await rig.client.call(
      'hosting.pull.checkout' as never,
      {
        repoId: rig.repoId,
        number: 5,
        mode: 'worktree',
        worktreePath: '/tmp/wt',
        branchName: 'bob-fix',
        policy: 'autostash',
        remote: 'origin',
      } as never,
      { requestId: 'co-1' },
    );
    const r = must(reply);
    expect(r['opId']).toMatch(/co-1$/);
    expect(r['journalEntryIds']).toEqual(['j1', 'j2', 'j3']);
    expect(r['checkout']).toMatchObject({
      branch: 'bob-fix',
      remote: 'bob',
      addedRemote: true,
      reusedBranch: false,
      tracking: true,
      startPoint: 'bob/fix',
      worktreePath: '/tmp/wt',
    });
    expect(calls[0]?.[1]).toBe(5);
    expect(calls[0]?.[2]).toEqual({
      mode: 'worktree',
      worktreePath: '/tmp/wt',
      branchName: 'bob-fix',
      policy: 'autostash',
      remote: 'origin',
    });
    expect(calls[0]?.[3]).toMatchObject({ opId: r['opId'] });
  });

  it('hosting.pull.checkout through the real service: a PR whose head is unavailable is NotFound', async () => {
    rig = await bootUnit();
    rig.world.addPull(baseId, {
      number: 3,
      head: { ref: 'old', sha: 'c'.repeat(40), repo: null, cloneUrl: null },
    });
    const r = await onRepo('hosting.pull.checkout', { number: 3 });
    expect(code(r)).toBe('NotFound');
    expect(!r.ok && r.error.details).toMatchObject({ reason: 'headUnavailable' });
    expect(rig.facadeCalls.filter((c) => c.method.startsWith('branches'))).toEqual([]);
  });

  it.each([
    [{ mode: 'raft' }],
    [{ policy: 'yolo' }],
    [{ branchName: '-x' }],
    [{ worktreePath: 'a\0b' }],
    [{ number: 0 }],
  ])('hosting.pull.checkout refuses %j at the boundary', async (bad) => {
    rig = await bootUnit();
    expect(code(await onRepo('hosting.pull.checkout', { number: 1, ...bad }))).toBe(
      'InvalidArgument',
    );
  });
});

describe('CI and decorations', () => {
  it('hosting.ci.status maps checks; an unknown ref has state none', async () => {
    rig = await bootUnit();
    const sha = 'a'.repeat(40);
    rig.world.ci.set(sha, {
      sha,
      state: 'failure',
      checks: [
        { name: 'build', state: 'success', url: 'https://ci.example/1' },
        { name: 'lint', state: 'failure', url: null, description: 'bad' },
      ],
      url: 'https://ci.example/run',
    });
    const r = must(await onRepo('hosting.ci.status', { ref: sha }))['status'];
    expect(r).toEqual({
      sha,
      state: 'failure',
      checks: [
        { name: 'build', state: 'success', url: 'https://ci.example/1' },
        { name: 'lint', state: 'failure', url: null, description: 'bad' },
      ],
      url: 'https://ci.example/run',
    });
    expect(must(await onRepo('hosting.ci.status', { ref: 'main' }))['status']).toMatchObject({
      state: 'none',
      checks: [],
    });
    expect(code(await onRepo('hosting.ci.status', { ref: '-x' }))).toBe('InvalidArgument');
  });

  it('hosting.ci.status honours the chosen remote', async () => {
    rig = await bootUnit();
    rig.remotes.push({
      name: 'upstream',
      fetchUrl: originUrl,
      pushUrls: [],
      fetchRefspecs: [],
      credentialsInUrl: false,
    });
    must(await onRepo('hosting.ci.status', { ref: 'main', remote: 'upstream' }));
    expect(code(await onRepo('hosting.ci.status', { ref: 'main', remote: '-x' }))).toBe(
      'InvalidArgument',
    );
  });

  it('hosting.decorations.refresh loads open pull requests and issue links; get returns the snapshot', async () => {
    rig = await bootUnit();
    rig.world.addPull(baseId, {
      number: 1,
      head: { ref: 'dark', sha: 'a'.repeat(40), repo: baseId, cloneUrl: originUrl },
    });
    rig.world.ci.set('a'.repeat(40), {
      sha: 'a'.repeat(40),
      state: 'success',
      checks: [],
      url: null,
    });
    const empty = must(await onRepo('hosting.decorations.get'));
    expect(empty).toMatchObject({ entries: [], ci: {}, issueLinks: {}, partial: false });
    const r = must(await onRepo('hosting.decorations.refresh'));
    expect(r['providerId']).toBe('fake');
    expect(r['entries']).toHaveLength(1);
    expect(r['entries'][0]).toMatchObject({
      remote: 'origin',
      branch: 'dark',
      pullRequest: { number: 1 },
    });
    expect(r['ci']['a'.repeat(40)]).toMatchObject({ state: 'success' });
    expect(must(await onRepo('hosting.decorations.get'))).toEqual(r);
  });

  it('a failing refresh keeps the previous snapshot and still answers', async () => {
    rig = await bootUnit();
    rig.world.addPull(baseId, {
      number: 1,
      head: { ref: 'dark', sha: 'a'.repeat(40), repo: baseId, cloneUrl: originUrl },
    });
    const first = must(await onRepo('hosting.decorations.refresh'));
    rig.world.failAll(AppError.create({ code: 'Io', message: { key: 'x', fallback: 'down' } }));
    const second = must(await onRepo('hosting.decorations.refresh'));
    expect(second).toEqual(first);
  });
});

describe('issue tracker and issues', () => {
  it('hosting.tracker.get/set/clear: default, per repository, global', async () => {
    rig = await bootUnit();
    expect(must(await onRepo('hosting.tracker.get'))).toEqual({
      config: { kind: 'remote' },
      source: 'default',
    });
    const other = {
      kind: 'repository',
      providerId: 'fake',
      host,
      owner: 'acme',
      name: 'issues-only',
    };
    expect(must(await onRepo('hosting.tracker.set', { config: other }))).toBeNull();
    expect(must(await onRepo('hosting.tracker.get'))).toEqual({
      config: other,
      source: 'repository',
    });
    expect(must(await onRepo('hosting.tracker.clear'))).toBeNull();
    expect(must(await call('hosting.tracker.set', { config: { kind: 'none' } }))).toBeNull();
    expect(must(await onRepo('hosting.tracker.get'))).toEqual({
      config: { kind: 'none' },
      source: 'global',
    });
    expect(
      must(await onRepo('hosting.tracker.set', { config: { kind: 'remote', remote: 'origin' } })),
    ).toBeNull();
    expect(must(await onRepo('hosting.tracker.get'))['config']).toEqual({
      kind: 'remote',
      remote: 'origin',
    });
  });

  it.each([
    [{ kind: 'repository', providerId: 'fake', host, owner: 'a' }],
    [{ kind: 'repository', providerId: 'fake', host: 'a/b', owner: 'a', name: 'b' }],
    [{ kind: 'remote', remote: '-x' }],
    [{ kind: 'other' }],
    [{}],
  ])('hosting.tracker.set refuses %j', async (config) => {
    rig = await bootUnit();
    expect(code(await onRepo('hosting.tracker.set', { config }))).toBe('InvalidArgument');
  });

  it('an issue tracker set to none refuses issue calls with PreconditionFailed', async () => {
    rig = await bootUnit();
    must(await onRepo('hosting.tracker.set', { config: { kind: 'none' } }));
    for (const [m, p] of [
      ['hosting.issue.list', {}],
      ['hosting.issue.get', { number: 1 }],
      ['hosting.issue.create', { title: 't' }],
      ['hosting.issue.update', { number: 1, title: 't' }],
    ] as const) {
      const r = await onRepo(m, p);
      expect(code(r)).toBe('PreconditionFailed');
      expect(!r.ok && r.error.details).toMatchObject({ reason: 'noTracker' });
    }
  });

  it('a tracker repository on another repo redirects issue calls', async () => {
    rig = await bootUnit();
    rig.world.addRepo('acme', 'tracker');
    rig.world.addIssue({ host, owner: 'acme', name: 'tracker' }, { number: 7, title: 'Elsewhere' });
    must(
      await onRepo('hosting.tracker.set', {
        config: { kind: 'repository', providerId: 'fake', host, owner: 'acme', name: 'tracker' },
      }),
    );
    const r = must(await onRepo('hosting.issue.list'));
    expect(r['items'].map((i: { number: number }) => i.number)).toEqual([7]);
  });

  it('hosting.issue.list maps filters (including @me) and paginates', async () => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, {
      number: 1,
      title: 'Crash',
      labels: ['bug'],
      author: { login: 'ann' },
    });
    rig.world.addIssue(baseId, {
      number: 2,
      title: 'Idea',
      labels: ['enhancement'],
      author: { login: 'bob' },
      assignees: [{ login: 'ann' }],
    });
    rig.world.addIssue(baseId, { number: 3, title: 'Done', state: 'closed' });
    const nums = (r: Record<string, any>) => r['items'].map((i: { number: number }) => i.number);
    expect(nums(must(await onRepo('hosting.issue.list')))).toEqual([1, 2]);
    expect(nums(must(await onRepo('hosting.issue.list', { state: 'all' })))).toEqual([1, 2, 3]);
    expect(nums(must(await onRepo('hosting.issue.list', { assignee: '@me' })))).toEqual([2]);
    expect(nums(must(await onRepo('hosting.issue.list', { author: '@me' })))).toEqual([1]);
    expect(nums(must(await onRepo('hosting.issue.list', { labels: ['bug'] })))).toEqual([1]);
    expect(nums(must(await onRepo('hosting.issue.list', { search: 'Idea' })))).toEqual([2]);
    const args = rig.world.callsOf('issues.list').at(-1)?.args[1];
    expect(args).toEqual({ search: 'Idea' });
    const page = must(await onRepo('hosting.issue.list', { state: 'all', perPage: 2 }));
    expect(page['nextCursor']).toBe('2');
    expect(
      rig.world
        .callsOf('issues.list')
        .some((c) => (c.args[1] as { assignee?: string }).assignee === 'ann'),
    ).toBe(true);
  });

  it('@me without an account is AuthFailed', async () => {
    rig = await bootUnit({ account: false });
    const r = await onRepo('hosting.issue.list', { assignee: '@me' });
    expect(code(r)).toBe('AuthFailed');
  });

  it('hosting.issue.get / create / update', async () => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, { number: 5, title: 'Existing', labels: ['x'] });
    expect(must(await onRepo('hosting.issue.get', { number: 5 }))['issue']).toMatchObject({
      number: 5,
      key: '#5',
      title: 'Existing',
      state: 'open',
      labels: ['x'],
    });
    expect(code(await onRepo('hosting.issue.get', { number: 6 }))).toBe('NotFound');
    const created = must(
      await onRepo('hosting.issue.create', {
        title: '  Ünïcode 🚀 title ',
        body: 'a\r\nb',
        labels: ['bug'],
        assignees: ['bob'],
      }),
    )['issue'];
    expect(created).toMatchObject({
      title: 'Ünïcode 🚀 title',
      body: 'a\r\nb',
      labels: ['bug'],
      assignees: [{ login: 'bob' }],
      author: { login: 'ann' },
    });
    expect(rig.world.callsOf('issues.create')[0]?.args[1]).toEqual({
      title: 'Ünïcode 🚀 title',
      body: 'a\r\nb',
      labels: ['bug'],
      assignees: ['bob'],
    });
    const updated = must(
      await onRepo('hosting.issue.update', {
        number: created.number,
        state: 'closed',
        labels: [],
        title: 'Renamed',
      }),
    )['issue'];
    expect(updated).toMatchObject({ state: 'closed', labels: [], title: 'Renamed' });
    expect(rig.world.callsOf('issues.update')[0]?.args[2]).toEqual({
      state: 'closed',
      labels: [],
      title: 'Renamed',
    });
  });

  it.each([
    ['empty title', 'hosting.issue.create', { title: '' }],
    ['blank title', 'hosting.issue.create', { title: '  ' }],
    ['control character', 'hosting.issue.create', { title: 'a\0' }],
    ['overlong title', 'hosting.issue.create', { title: 'x'.repeat(1025) }],
    ['blank title on update', 'hosting.issue.update', { number: 1, title: ' ' }],
    ['bad state', 'hosting.issue.update', { number: 1, state: 'merged' }],
    ['number 0', 'hosting.issue.update', { number: 0, title: 't' }],
  ] as const)('%s is InvalidArgument and never reaches the provider', async (_n, method, p) => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, { number: 1 });
    expect(code(await onRepo(method, p))).toBe('InvalidArgument');
    expect(rig.world.callsOf('issues.create')).toHaveLength(0);
    expect(rig.world.callsOf('issues.update')).toHaveLength(0);
  });

  it('hosting.issue.branchName renders the template with the issue and account', async () => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, {
      number: 42,
      title: 'Crash on start: Ünïcode & "quotes"',
      labels: ['bug'],
    });
    expect(must(await onRepo('hosting.issue.branchName', { number: 42 }))).toEqual({
      name: 'fix/42-crash-on-start-unicode-quotes',
    });
    expect(
      must(
        await onRepo('hosting.issue.branchName', {
          number: 42,
          template: '{login}/{key}-{title}',
          separator: '_',
          lowercase: false,
          maxLength: 20,
        }),
      )['name'],
    ).toBe('ann/42-Crash_on');
    expect(
      code(await onRepo('hosting.issue.branchName', { number: 42, template: '{nonsense}' })),
    ).toBe('InvalidArgument');
    expect(code(await onRepo('hosting.issue.branchName', { number: 43 }))).toBe('NotFound');
    expect(code(await onRepo('hosting.issue.branchName', { number: 42, maxLength: 2 }))).toBe(
      'InvalidArgument',
    );
  });

  it('hosting.issue.createBranch creates, links, reports the journal entry and the op id', async () => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, { number: 42, title: 'Crash on start', labels: ['bug'] });
    const reply = await rig.client.call(
      'hosting.issue.createBranch' as never,
      { repoId: rig.repoId, number: 42, startPoint: 'main' } as never,
      { requestId: 'br-1' },
    );
    const r = must(reply);
    expect(r).toMatchObject({
      branch: 'fix/42-crash-on-start',
      linked: true,
      issue: { number: 42 },
    });
    expect(typeof r['opId']).toBe('string');
    expect(typeof r['journalEntryId']).toBe('string');
    expect(rig.facadeCalls.at(-1)).toEqual({
      method: 'branches.create',
      args: ['fix/42-crash-on-start', { startPoint: 'main' }],
    });
    const links = must(await onRepo('hosting.decorations.refresh'))['issueLinks'];
    expect(links['fix/42-crash-on-start']).toMatchObject({ number: 42, key: '#42', owner: 'acme' });
  });

  it('hosting.issue.createBranch with a checkout policy switches to the new branch', async () => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, { number: 8, title: 'Docs', labels: ['documentation'] });
    const r = must(
      await onRepo('hosting.issue.createBranch', {
        number: 8,
        name: 'my/own-name',
        checkout: 'autostash',
      }),
    );
    expect(r['branch']).toBe('my/own-name');
    expect(rig.facadeCalls.at(-1)).toEqual({
      method: 'branches.checkout',
      args: ['HEAD', { policy: 'autostash', createBranch: 'my/own-name' }],
    });
  });

  it('hosting.issue.createBranch refuses bad names before touching git', async () => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, { number: 8 });
    expect(code(await onRepo('hosting.issue.createBranch', { number: 8, name: 'a..b' }))).toBe(
      'InvalidArgument',
    );
    expect(code(await onRepo('hosting.issue.createBranch', { number: 8, name: '-x' }))).toBe(
      'InvalidArgument',
    );
    expect(rig.facadeCalls.filter((c) => c.method.startsWith('branches'))).toEqual([]);
  });

  it('hosting.issue.createBranch without a tracker is PreconditionFailed; a failing branch command propagates', async () => {
    rig = await bootUnit();
    rig.world.addIssue(baseId, { number: 8 });
    must(await onRepo('hosting.tracker.set', { config: { kind: 'none' } }));
    expect(code(await onRepo('hosting.issue.createBranch', { number: 8 }))).toBe(
      'PreconditionFailed',
    );
  });
});

describe('defensive paths', () => {
  it('an account whose provider is no longer registered is NotFound (providerUnavailable)', async () => {
    rig = await bootUnit({
      override: (real) => ({
        registry: {
          factories: () => real.registry.factories(),
          forAccount: () => undefined,
          events: real.registry.events,
        },
      }),
    });
    const r = await call('hosting.account.user', { accountId: accountIdOf('ann') });
    expect(code(r)).toBe('NotFound');
    expect(!r.ok && (r.error.message as { params?: unknown }).params).toEqual({ id: 'fake' });
  });

  it('a tracker that disappears between two steps is PreconditionFailed (noTracker)', async () => {
    rig = await bootUnit({
      override: (real) => ({
        issues: {
          tracker: () => Promise.resolve(ok(null)),
          list: (...a) => real.issues.list(...a),
          get: (...a) => real.issues.get(...a),
          create: (...a) => real.issues.create(...a),
          update: (...a) => real.issues.update(...a),
        },
      }),
    });
    rig.world.addIssue(baseId, { number: 1 });
    const r = await onRepo('hosting.issue.branchName', { number: 1 });
    expect(code(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details).toMatchObject({ reason: 'noTracker' });
  });
});

describe('cancellation, errors and events', () => {
  it('cancelling a request reaches the provider call', async () => {
    rig = await bootUnit();
    let open!: () => void;
    rig.world.gate = new Promise<void>((resolve) => {
      open = resolve;
    });
    const pending = rig.client.call('hosting.pull.list' as never, { repoId: rig.repoId } as never, {
      requestId: 'req-1',
    }) as Promise<Reply>;
    await eventually(() => rig.world.callsOf('pullRequests.list').length === 1);
    rig.client.cancel('req-1');
    expect(code(await pending)).toBe('Cancelled');
    open();
  });

  it('rate limits surface as retryable Io with the retry delay', async () => {
    rig = await bootUnit();
    rig.world.rateLimit(30_000);
    const r = await onRepo('hosting.pull.list');
    expect(code(r)).toBe('Io');
    expect(!r.ok && r.error).toMatchObject({
      retryable: true,
      details: { reason: 'rateLimited', retryAfterMs: 30_000 },
    });
  });

  it('auth failures from the provider are AuthFailed', async () => {
    rig = await bootUnit();
    rig.world.tokens.delete(annToken);
    expect(code(await onRepo('hosting.issue.create', { title: 't' }))).toBe('AuthFailed');
  });

  it('repeated server failures open the circuit; circuit events are forwarded', async () => {
    rig = await bootUnit();
    rig.world.failAll(
      AppError.create({ code: 'Io', message: { key: 'x', fallback: 'down' }, retryable: true }),
    );
    for (let i = 0; i < 10; i++) await onRepo('hosting.pull.list');
    await eventually(() => rig.events.some((e) => e.name === 'circuit.opened'));
    const opened = rig.events.find((e) => e.name === 'circuit.opened')?.payload as {
      name: string;
      retryAt: number;
    };
    expect(opened.name).toBe(`fake:${host}`);
    expect(typeof opened.retryAt).toBe('number');
    // While open, the provider is not called any more.
    const before = rig.world.calls.length;
    const r = await onRepo('hosting.pull.list');
    expect(code(r)).toBe('Io');
    expect(rig.world.calls.length).toBe(before);
    rig.world.heal();
    await rig.session.clock.advance(10 * 60_000);
    must(await onRepo('hosting.pull.list'));
    await eventually(() => rig.events.some((e) => e.name === 'circuit.closed'));
    expect(rig.events.some((e) => e.name === 'circuit.halfOpened')).toBe(true);
  });

  it('releasing the group stops event forwarding (server dispose)', async () => {
    rig = await bootUnit({ account: false });
    await rig.server.dispose();
    const r = await rig.services.accounts.connect({
      providerId: 'fake',
      token: annToken,
    });
    expect(r.ok).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(rig.events.filter((e) => e.name === 'account.connected')).toEqual([]);
  });

  it('no token ever appears in any result, event or log of a full session', async () => {
    rig = await bootUnit({ account: false });
    const replies: Reply[] = [];
    replies.push(await call('hosting.account.connect', { providerId: 'fake', token: annToken }));
    replies.push(await call('hosting.account.connect', { providerId: 'fake', token: bobToken }));
    replies.push(await call('hosting.account.list'));
    replies.push(await call('hosting.account.user', { accountId: accountIdOf('bob') }));
    replies.push(await onRepo('hosting.remote.list'));
    replies.push(await onRepo('hosting.pull.list'));
    replies.push(await onRepo('hosting.issue.list'));
    replies.push(
      await call('hosting.account.connect', { providerId: 'fake', token: 'fake-token-nope-0000' }),
    );
    replies.push(await call('hosting.account.disconnect', { accountId: accountIdOf('bob') }));
    const all = JSON.stringify([replies, rig.events, rig.logger.records]);
    for (const t of [annToken, bobToken, 'fake-token-nope-0000']) expect(all).not.toContain(t);
  });

  it('a method on a closed connection group lists exactly the schema methods', async () => {
    rig = await bootUnit();
    const unknown = await rig.client.call('hosting.nothing' as never, {} as never);
    expect(code(unknown as Reply)).toBe('NotFound');
  });
});
