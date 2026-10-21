import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';
import { FakeClock } from '@git-averse/testing';

import { InMemorySessionStore } from './index.js';

describe('InMemorySessionStore', () => {
  const c = (over: object = {}) => ({
    protocol: 'https',
    host: 'example.org',
    username: 'ann',
    password: secret('pw'),
    ...over,
  });

  it('ignores the path (credential.useHttpPath=false semantics)', async () => {
    const s = new InMemorySessionStore();
    await s.approve(c({ path: 'a/b' }));
    const r = await s.fill('https://example.org/other/repo');
    expect(r.ok && r.value?.username).toBe('ann');
  });

  it('fill returns the most recently approved account', async () => {
    const s = new InMemorySessionStore();
    await s.approve(c({ username: 'ann' }));
    await s.approve(c({ username: 'bob' }));
    await s.approve(c({ username: 'ann', password: secret('again') }));
    const r = await s.fill('https://example.org/x');
    expect(r.ok && r.value).toMatchObject({ username: 'ann', password: 'again' });
    expect(s.size).toBe(2);
  });

  it('reject with a password only erases a matching password', async () => {
    const s = new InMemorySessionStore();
    await s.approve(c({ password: secret('current') }));
    await s.reject(c({ password: secret('stale') }));
    expect(s.size).toBe(1);
    await s.reject(c({ password: secret('current') }));
    expect(s.size).toBe(0);
  });

  it('reject without username erases every account of the host', async () => {
    const s = new InMemorySessionStore();
    await s.approve(c({ username: 'ann' }));
    await s.approve(c({ username: 'bob' }));
    await s.approve(c({ host: 'other.org' }));
    await s.reject({ protocol: 'https', host: 'example.org' });
    expect(s.size).toBe(1);
  });

  it('drops credentials past password_expiry_utc when a clock is given', async () => {
    const clock = new FakeClock();
    const nowSeconds = Math.floor(clock.now() / 1000);
    const s = new InMemorySessionStore({ clock });
    await s.approve(c({ passwordExpiryUtc: nowSeconds + 60 }));
    expect((await s.fill('https://example.org/x')).ok).toBe(true);
    const before = await s.fill('https://example.org/x');
    expect(before.ok && before.value).not.toBeNull();
    await clock.advance(61_000);
    expect(await s.fill('https://example.org/x')).toEqual({ ok: true, value: null });
    expect(s.size).toBe(0);
  });

  it('keeps expired credentials when there is no clock (expiry is advisory)', async () => {
    const s = new InMemorySessionStore();
    await s.approve(c({ passwordExpiryUtc: 1 }));
    const r = await s.fill('https://example.org/x');
    expect(r.ok && r.value).not.toBeNull();
  });

  it('holds many credentials', async () => {
    const s = new InMemorySessionStore();
    for (let i = 0; i < 2000; i++) await s.approve(c({ host: `h${String(i)}.org` }));
    expect(s.size).toBe(2000);
    const r = await s.fill('https://h1999.org/x');
    expect(r.ok && r.value?.host).toBe('h1999.org');
  });

  it('size never exposes secrets and forgetAll empties the store', async () => {
    const s = new InMemorySessionStore();
    await s.approve(c());
    await s.forgetAll();
    expect(s.size).toBe(0);
  });
});
