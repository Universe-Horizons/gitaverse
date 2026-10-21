/**
 * CredentialStorePort contract suite (ADR-0003 layer C): behaviour every implementation shows.
 * Bound to InMemorySessionStore (unit) and to GitCredentialStore over real git with a fake
 * helper (integration).
 */
import { describe, expect, it, onTestFinished } from 'vitest';

import { AppError, secret, type Result } from '@git-averse/kernel';

import type { CredentialStorePort } from './types.js';

export interface CredentialContractSubject {
  readonly store: CredentialStorePort;
  dispose?(): Promise<void>;
}

const abortedSignal = (): AbortSignal => {
  const ac = new AbortController();
  ac.abort();
  return ac.signal;
};
const codeOf = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);

/** Registers the contract; `make` builds a fresh, empty store per test. */
export function credentialStoreContract(
  label: string,
  make: () => Promise<CredentialContractSubject>,
  opts: { readonly skip?: boolean } = {},
): void {
  describe.skipIf(opts.skip === true)(`CredentialStorePort contract [${label}]`, () => {
    const subject = async (): Promise<CredentialStorePort> => {
      const s = await make();
      if (s.dispose !== undefined) {
        onTestFinished(async () => {
          await s.dispose?.();
        });
      }
      return s.store;
    };
    const cred = (host = 'example.org', username = 'ann', password = 'pw-1') => ({
      protocol: 'https',
      host,
      username,
      password: secret(password),
    });

    it('fill on an unknown host is Ok(null)', async () => {
      const store = await subject();
      expect(await store.fill('https://nothing.example.org/r.git')).toEqual({
        ok: true,
        value: null,
      });
    });

    it('approve then fill returns the credential', async () => {
      const store = await subject();
      expect((await store.approve(cred())).ok).toBe(true);
      const r = await store.fill('https://example.org/acme/r.git');
      expect(r.ok && r.value).toMatchObject({
        protocol: 'https',
        host: 'example.org',
        username: 'ann',
        password: 'pw-1',
      });
    });

    it('credentials are per host and protocol', async () => {
      const store = await subject();
      await store.approve(cred('a.example.org', 'ann', 'pa'));
      await store.approve(cred('b.example.org', 'bob', 'pb'));
      const a = await store.fill('https://a.example.org/x');
      const b = await store.fill('https://b.example.org/x');
      const other = await store.fill('http://a.example.org/x');
      expect(a.ok && a.value?.password).toBe('pa');
      expect(b.ok && b.value?.password).toBe('pb');
      expect(other).toEqual({ ok: true, value: null });
    });

    it('a username in the URL selects that account', async () => {
      const store = await subject();
      await store.approve(cred('example.org', 'ann', 'pa'));
      await store.approve(cred('example.org', 'bob', 'pb'));
      const r = await store.fill('https://ann@example.org/x');
      expect(r.ok && r.value?.password).toBe('pa');
    });

    it('approving again replaces the password of that account', async () => {
      const store = await subject();
      await store.approve(cred('example.org', 'ann', 'old'));
      await store.approve(cred('example.org', 'ann', 'new'));
      const r = await store.fill('https://example.org/x');
      expect(r.ok && r.value?.password).toBe('new');
    });

    it('reject erases the credential; rejecting something unknown succeeds', async () => {
      const store = await subject();
      await store.approve(cred());
      expect(
        (await store.reject({ protocol: 'https', host: 'example.org', username: 'ann' })).ok,
      ).toBe(true);
      expect(await store.fill('https://example.org/x')).toEqual({ ok: true, value: null });
      expect((await store.reject({ protocol: 'https', host: 'never.example.org' })).ok).toBe(true);
    });

    it('forgetAll erases everything it approved and is idempotent', async () => {
      const store = await subject();
      await store.approve(cred('a.example.org'));
      await store.approve(cred('b.example.org', 'bob', 'pb'));
      expect((await store.forgetAll()).ok).toBe(true);
      expect(await store.fill('https://a.example.org/x')).toEqual({ ok: true, value: null });
      expect(await store.fill('https://b.example.org/x')).toEqual({ ok: true, value: null });
      expect((await store.forgetAll()).ok).toBe(true);
    });

    it('approve needs a username and a password', async () => {
      const store = await subject();
      expect(
        codeOf(await store.approve({ protocol: 'https', host: 'example.org', username: 'ann' })),
      ).toBe('InvalidArgument');
      expect(
        codeOf(
          await store.approve({ protocol: 'https', host: 'example.org', password: secret('x') }),
        ),
      ).toBe('InvalidArgument');
    });

    it('rejects unusable input with InvalidArgument (including injection attempts)', async () => {
      const store = await subject();
      expect(codeOf(await store.fill('not a url'))).toBe('InvalidArgument');
      expect(codeOf(await store.fill('https://example.org/x\nhost=evil.org'))).toBe(
        'InvalidArgument',
      );
      expect(codeOf(await store.approve({ ...cred(), username: 'ann\npassword=x' }))).toBe(
        'InvalidArgument',
      );
      expect(codeOf(await store.reject({ protocol: 'https', host: 'a b' }))).toBe(
        'InvalidArgument',
      );
    });

    it('unicode usernames and passwords survive a round trip', async () => {
      const store = await subject();
      await store.approve(cred('example.org', 'Ålvaro 日本', 'pä=ß ☃ x'));
      const r = await store.fill('https://example.org/x');
      expect(r.ok && r.value).toMatchObject({ username: 'Ålvaro 日本', password: 'pä=ß ☃ x' });
    });

    it('reports Cancelled for an already aborted signal on every operation', async () => {
      const store = await subject();
      const o = { signal: abortedSignal() };
      expect(codeOf(await store.fill('https://example.org/x', o))).toBe('Cancelled');
      expect(codeOf(await store.approve(cred(), o))).toBe('Cancelled');
      expect(codeOf(await store.reject(cred(), o))).toBe('Cancelled');
      expect(codeOf(await store.forgetAll(o))).toBe('Cancelled');
    });

    it('returns AppError-shaped failures and never rejects', async () => {
      const store = await subject();
      const r = await store.fill('');
      expect(!r.ok && AppError.is(r.error)).toBe(true);
    });
  });
}
