import { describe, expect, it } from 'vitest';

import { AppError, err, ok, secret } from '@git-averse/kernel';

import { codeOf, must } from './__fixtures__/fakes.js';
import { annToken, bobToken, harness } from './__fixtures__/harness.js';
import { accountId, accountsDocumentName, tokenUrl } from './accounts.js';

const ioErr = (retryable = false) =>
  AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' }, retryable });

describe('AccountService', () => {
  it('connect verifies the token, stores it, records the account (no secret in the record)', async () => {
    const h = harness();
    const events: string[] = [];
    h.accounts.events.on('account.connected', (e) => events.push(e.account.id));
    const a = must(
      await h.accounts.connect({
        providerId: 'fake',
        token: annToken,
        owners: [' acme ', 'ACME', ''],
      }),
    );
    expect(a).toMatchObject({
      id: 'fake:fake.example:ann',
      providerId: 'fake',
      host: 'fake.example',
      login: 'ann',
      displayName: 'Ann A',
      auth: 'pat',
      owners: ['acme'],
      isDefault: true,
    });
    expect(events).toEqual([a.id]);
    expect(h.tokens.creds.get('fake.example\nann')?.password).toBe(annToken);
    const stored = await h.store.read(accountsDocumentName);
    expect(JSON.stringify(stored)).not.toContain(annToken);
    expect(must(await h.accounts.list())).toEqual([a]);
    expect(must(await h.accounts.get(a.id))).toEqual(a);
  });

  it('several accounts on one host: the first is default; makeDefault moves it', async () => {
    const h = harness();
    const ann = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    await h.clock.advance(5);
    const bob = must(await h.accounts.connect({ providerId: 'fake', token: bobToken }));
    expect(ann.isDefault).toBe(true);
    expect(bob.isDefault).toBe(false);
    must(await h.accounts.connect({ providerId: 'fake', token: bobToken, makeDefault: true }));
    const all = must(await h.accounts.list());
    expect(all.map((x) => [x.login, x.isDefault])).toEqual([
      ['ann', false],
      ['bob', true],
    ]);
    must(await h.accounts.setDefault(ann.id));
    expect(must(await h.accounts.list()).map((x) => x.isDefault)).toEqual([true, false]);
    expect(must(await h.accounts.match('fake.example', 'zzz'))?.login).toBe('ann');
    expect(must(await h.accounts.match('fake.example', 'bob'))?.login).toBe('bob');
  });

  it('reconnecting the same login replaces the token and keeps settings and addedAt', async () => {
    const h = harness();
    const first = must(
      await h.accounts.connect({
        providerId: 'fake',
        token: annToken,
        owners: ['acme'],
        scopes: ['repo'],
      }),
    );
    const newToken = secret('fake-token-ann-0003');
    h.world.tokens.set(newToken, 'ann');
    await h.clock.advance(1000);
    const again = must(await h.accounts.connect({ providerId: 'fake', token: newToken }));
    expect(again.addedAt).toBe(first.addedAt);
    expect(again.owners).toEqual(['acme']);
    expect(again.scopes).toEqual(['repo']);
    expect(must(await h.accounts.list())).toHaveLength(1);
    expect(must(await h.accounts.token(again))).toBe(newToken);
  });

  it('connect refuses unknown providers, bad hosts/URLs/owners and empty tokens, storing nothing', async () => {
    const h = harness();
    expect(codeOf(await h.accounts.connect({ providerId: 'nope', token: annToken }))).toBe(
      'NotFound',
    );
    expect(
      codeOf(await h.accounts.connect({ providerId: 'fake', host: '  ', token: annToken })),
    ).toBe('InvalidArgument');
    expect(
      codeOf(await h.accounts.connect({ providerId: 'fake', host: 'a b', token: annToken })),
    ).toBe('InvalidArgument');
    expect(
      codeOf(await h.accounts.connect({ providerId: 'fake', baseUrl: 'ftp://x', token: annToken })),
    ).toBe('InvalidArgument');
    expect(
      codeOf(
        await h.accounts.connect({
          providerId: 'fake',
          baseUrl: 'https://u:p@x/',
          token: annToken,
        }),
      ),
    ).toBe('InvalidArgument');
    expect(codeOf(await h.accounts.connect({ providerId: 'fake', token: secret('') }))).toBe(
      'InvalidArgument',
    );
    expect(
      codeOf(await h.accounts.connect({ providerId: 'fake', token: annToken, owners: ['a b'] })),
    ).toBe('InvalidArgument');
    expect(
      codeOf(
        await h.accounts.connect({ providerId: 'fake', token: annToken, owners: ['a\u0000'] }),
      ),
    ).toBe('InvalidArgument');
    expect(
      codeOf(await h.accounts.connect({ providerId: 'fake', token: secret('fake-wrong-token') })),
    ).toBe('AuthFailed');
    expect(h.tokens.creds.size).toBe(0);
    expect(must(await h.accounts.list())).toEqual([]);
  });

  it('a self-hosted provider without a default host needs one', async () => {
    const h = harness();
    const f = h.registry.factory('fake');
    if (f === undefined) throw new Error('x');
    h.registry.register({ ...f, id: 'selfhosted', defaultHosts: [] });
    expect(codeOf(await h.accounts.connect({ providerId: 'selfhosted', token: annToken }))).toBe(
      'InvalidArgument',
    );
    const a = must(
      await h.accounts.connect({
        providerId: 'selfhosted',
        host: 'FAKE.example:443',
        baseUrl: 'https://fake.example/api/v4',
        token: annToken,
      }),
    );
    expect(a.host).toBe('fake.example');
    expect(a.baseUrl).toBe('https://fake.example/api/v4');
  });

  it('when recording fails after the token was stored, the token is erased again', async () => {
    const h = harness();
    h.store.failNext('write', 'Io');
    expect(codeOf(await h.accounts.connect({ providerId: 'fake', token: annToken }))).toBe('Io');
    expect(h.tokens.creds.size).toBe(0);
    expect(h.tokens.ops).toEqual(['approve fake.example ann', 'reject fake.example ann']);
  });

  it('a failing rollback is logged; a failing token store aborts connect', async () => {
    const h = harness();
    h.store.failNext('write', 'Io');
    h.tokens.failReject = ioErr();
    expect(codeOf(await h.accounts.connect({ providerId: 'fake', token: annToken }))).toBe('Io');
    expect(h.logger.messages('warn')).toContain('token rollback failed');
    h.tokens.failApprove = ioErr();
    expect(codeOf(await h.accounts.connect({ providerId: 'fake', token: bobToken }))).toBe('Io');
  });

  it('concurrent writers: Stale is retried with the fresh document', async () => {
    const h = harness();
    must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    h.store.failNext('write', 'Stale');
    must(await h.accounts.connect({ providerId: 'fake', token: bobToken }));
    expect(must(await h.accounts.list()).map((a) => a.login)).toEqual(['ann', 'bob']);
  });

  it('update changes owners and display name; unknown ids are NotFound', async () => {
    const h = harness();
    const a = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    const updated: string[] = [];
    h.accounts.events.on('account.updated', (e) => updated.push(e.account.owners.join(',')));
    const u = must(
      await h.accounts.update(a.id, { owners: ['acme', 'zeta'], displayName: 'Work' }),
    );
    expect(u.owners).toEqual(['acme', 'zeta']);
    expect(u.displayName).toBe('Work');
    expect(must(await h.accounts.update(a.id, {})).owners).toEqual(['acme', 'zeta']);
    expect(updated).toEqual(['acme,zeta', 'acme,zeta']);
    expect(codeOf(await h.accounts.update('nope', {}))).toBe('NotFound');
    expect(codeOf(await h.accounts.update(a.id, { owners: ['bad owner'] }))).toBe(
      'InvalidArgument',
    );
    expect(codeOf(await h.accounts.setDefault('nope'))).toBe('NotFound');
    expect(codeOf(await h.accounts.get('nope'))).toBe('NotFound');
  });

  it('disconnect erases the token, removes the record and passes the default on', async () => {
    const h = harness();
    const ann = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    const bob = must(await h.accounts.connect({ providerId: 'fake', token: bobToken }));
    const gone: string[] = [];
    h.accounts.events.on('account.disconnected', (e) => gone.push(e.id));
    must(await h.accounts.disconnect(ann.id));
    expect(gone).toEqual([ann.id]);
    expect(h.tokens.creds.has('fake.example\nann')).toBe(false);
    expect(must(await h.accounts.list())).toEqual([{ ...bob, isDefault: true }]);
    must(await h.accounts.disconnect(bob.id));
    expect(must(await h.accounts.list())).toEqual([]);
    expect(codeOf(await h.accounts.disconnect(bob.id))).toBe('NotFound');
  });

  it('disconnect keeps the record when the token cannot be erased; read errors pass through', async () => {
    const h = harness();
    const ann = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    h.tokens.failReject = ioErr();
    expect(codeOf(await h.accounts.disconnect(ann.id))).toBe('Io');
    expect(must(await h.accounts.list())).toHaveLength(1);
    h.tokens.failReject = undefined;
    h.store.failNext('write', 'Io');
    expect(codeOf(await h.accounts.disconnect(ann.id))).toBe('Io');
    h.store.failNext('read', 'Io');
    expect(codeOf(await h.accounts.list())).toBe('Io');
    h.store.failNext('read', 'Io');
    expect(codeOf(await h.accounts.match('h', 'o'))).toBe('Io');
  });

  it('invalid stored data is ParseError (never silently dropped)', async () => {
    const h = harness();
    h.store.simulateExternalChange(accountsDocumentName, { version: 1, accounts: [{ id: 'x' }] });
    expect(codeOf(await h.accounts.list())).toBe('ParseError');
    h.store.simulateExternalChange(accountsDocumentName, { version: 2, accounts: [] });
    expect(codeOf(await h.accounts.list())).toBe('ParseError');
  });

  it('token(): missing token is AuthFailed (tokenMissing), store errors pass through', async () => {
    const h = harness();
    const a = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    h.tokens.creds.clear();
    const r = await h.accounts.token(a);
    expect(codeOf(r)).toBe('AuthFailed');
    expect(!r.ok && r.error.details['reason']).toBe('tokenMissing');
    h.tokens.failFill = ioErr();
    expect(codeOf(await h.accounts.token(a))).toBe('Io');
  });

  it('token(): expired OAuth tokens are refreshed once (shared by concurrent callers) and stored', async () => {
    const h = harness();
    const a = must(
      await h.accounts.connect({
        providerId: 'fake',
        token: annToken,
        auth: 'oauth',
        refreshToken: secret('fake-refresh-1'),
        expiresAt: h.clock.now() + 3_600_000,
      }),
    );
    expect(a.auth).toBe('oauth');
    expect(must(await h.accounts.token(a))).toBe(annToken);
    let refreshes = 0;
    const fresh = secret('fake-token-ann-fresh');
    h.accounts.useRefresher((acc, rt) => {
      refreshes++;
      expect(acc.id).toBe(a.id);
      expect(rt).toBe('fake-refresh-1');
      return Promise.resolve(
        ok({ accessToken: fresh, expiresAt: h.clock.now() + 7_200_000, scopes: [] }),
      );
    });
    await h.clock.advance(3_600_000 - 30_000);
    const [t1, t2] = await Promise.all([h.accounts.token(a), h.accounts.token(a)]);
    expect(must(t1)).toBe(fresh);
    expect(must(t2)).toBe(fresh);
    expect(refreshes).toBe(1);
    const cred = h.tokens.creds.get('fake.example\nann');
    expect(cred?.password).toBe(fresh);
    expect(cred?.oauthRefreshToken).toBe('fake-refresh-1');
    expect(must(await h.accounts.token(a))).toBe(fresh);
    expect(refreshes).toBe(1);
  });

  it('token(): refresh refused -> tokenExpired; other refresh errors pass through; store failure is logged', async () => {
    const h = harness();
    const a = must(
      await h.accounts.connect({
        providerId: 'fake',
        token: annToken,
        refreshToken: secret('fake-refresh-2'),
        expiresAt: h.clock.now() + 1000,
      }),
    );
    h.accounts.useRefresher(() =>
      Promise.resolve(
        err(AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'no' } })),
      ),
    );
    const r = await h.accounts.token(a);
    expect(!r.ok && r.error.details['reason']).toBe('tokenExpired');
    h.accounts.useRefresher(() => Promise.resolve(err(ioErr(true))));
    expect(codeOf(await h.accounts.token(a))).toBe('Io');
    h.accounts.useRefresher(() =>
      Promise.resolve(ok({ accessToken: secret('fake-token-new'), scopes: [] })),
    );
    h.tokens.failApprove = ioErr();
    expect(must(await h.accounts.token(a))).toBe('fake-token-new');
    expect(h.logger.messages('warn')).toContain('refreshed token not stored');
  });

  it('token(): without refresh token or refresher, a near-expiry token is used until it expires', async () => {
    const h = harness();
    const a = must(
      await h.accounts.connect({
        providerId: 'fake',
        token: annToken,
        expiresAt: h.clock.now() + 30_000,
      }),
    );
    expect(must(await h.accounts.token(a))).toBe(annToken);
    await h.clock.advance(30_000);
    const r = await h.accounts.token(a);
    expect(codeOf(r)).toBe('AuthFailed');
    expect(!r.ok && r.error.details['reason']).toBe('tokenExpired');
    expect(JSON.stringify(r)).not.toContain(annToken);
  });

  it('helpers: accountId and tokenUrl', () => {
    expect(accountId('fake', 'Fake.Example:443', 'Ann')).toBe('fake:fake.example:ann');
    expect(tokenUrl({ host: 'h', login: 'a b@c' })).toBe('https://a%20b%40c@h/');
  });

  it('a throwing listener is logged and does not fail the operation', async () => {
    const h = harness();
    h.accounts.events.on('account.connected', () => {
      throw new Error('ui bug');
    });
    must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    expect(h.logger.messages('error')).toContain('account listener failed');
  });
});
