import { describe, expect, it } from 'vitest';

import type { Identity } from '@git-averse/domain';
import {
  AppError,
  deferred,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';
import type { HttpRequest } from '@git-averse/ports';
import {
  FakeClock,
  FakeHttpClient,
  InMemoryDocumentStore,
  RecordingLogger,
} from '@git-averse/testing';

import {
  AvatarService,
  GravatarProvider,
  avatarColor,
  avatarPaletteSize,
  initialsOf,
  type AvatarProvider,
} from './avatar-service.js';
import { sha256Hex } from './internal/sha256.js';

const ada: Identity = { name: 'Ada Lovelace', email: ' Ada@Example.com ' };
const adaHash = sha256Hex('ada@example.com');
const adaUrl = `https://gravatar.com/avatar/${adaHash}?s=64&d=404`;

describe('initialsOf / avatarColor', () => {
  it.each([
    [{ name: 'Ada Lovelace', email: 'a@x' }, 'AL'],
    [{ name: '  ada   king  lovelace ', email: 'a@x' }, 'AL'],
    [{ name: 'josé', email: 'j@x' }, 'J'],
    [{ name: 'Élodie Ünal', email: 'e@x' }, 'ÉÜ'],
    [{ name: '(bot) [ci]', email: 'ci@x' }, 'BC'],
    [{ name: '张 伟', email: 'z@x' }, '张伟'],
    [{ name: '𝒜da 𝒷', email: 'z@x' }, '𝒜𝒷'],
    [{ name: '', email: 'zed@example.com' }, 'Z'],
    [{ name: '---', email: '' }, '?'],
    [{ name: '', email: '@nolocal' }, '?'],
  ])('%j → %s', (identity, expected) => {
    expect(initialsOf(identity)).toBe(expected);
  });

  it('colours are stable, normalised by email case and spaces, and in the palette', () => {
    expect(avatarColor(ada)).toBe(avatarColor({ name: 'Other', email: 'ada@example.com' }));
    expect(avatarColor({ name: 'x', email: '' })).toBe(avatarColor({ name: 'x', email: '  ' }));
    for (let i = 0; i < 200; i++) {
      const c = avatarColor({ name: '', email: `u${String(i)}@x.org` });
      expect(c).toBeGreaterThanOrEqual(0);
      expect(c).toBeLessThan(avatarPaletteSize);
    }
  });
});

describe('AvatarService', () => {
  it('falls back to initials without providers', async () => {
    const svc = new AvatarService([], new InMemoryDocumentStore());
    expect(await svc.resolve(ada)).toEqual(
      ok({ kind: 'initials', initials: 'AL', color: avatarColor(ada) }),
    );
  });

  it('never calls HTTP while Gravatar is disabled', async () => {
    const http = new FakeHttpClient();
    let enabled = false;
    const svc = new AvatarService(
      [new GravatarProvider({ enabled: () => enabled })],
      new InMemoryDocumentStore(),
      http,
    );
    expect((await svc.resolve(ada)).ok && http.requests).toEqual([]);
    const r = await svc.resolve({ name: 'Bob', email: 'bob@example.com' });
    expect(r.ok && r.value.kind).toBe('initials');
    expect(http.requests).toEqual([]);
    enabled = true;
    svc.clear();
    http.route({ method: 'HEAD', url: /gravatar\.com/ }, { status: 404 });
    await svc.resolve(ada);
    expect(http.requests).toHaveLength(1);
  });

  it('Gravatar opt-in: HEAD with d=404, image on 200, remembered in memory and in the store', async () => {
    const http = new FakeHttpClient();
    http.route({ method: 'HEAD', url: adaUrl }, { status: 200 });
    const store = new InMemoryDocumentStore();
    const gravatar = new GravatarProvider({ enabled: () => true });
    const svc = new AvatarService([gravatar], store, http);
    const r = await svc.resolve(ada);
    expect(r).toEqual(
      ok({
        kind: 'image',
        url: adaUrl,
        provider: 'gravatar',
        initials: 'AL',
        color: avatarColor(ada),
      }),
    );
    expect(http.requests.map((q: HttpRequest) => [q.method, q.url])).toEqual([['HEAD', adaUrl]]);
    await svc.resolve(ada);
    expect(http.requests).toHaveLength(1);
    // A second service (another process) reads the remembered answer from the store.
    const again = new AvatarService([gravatar], store, http);
    expect((await again.resolve(ada)).ok).toBe(true);
    expect(http.requests).toHaveLength(1);
    expect(gravatar.urlFor('ADA@example.com ')).toBe(adaUrl);
  });

  it('404 means initials; other statuses and transport errors are not remembered', async () => {
    const http = new FakeHttpClient();
    const store = new InMemoryDocumentStore();
    const logger = new RecordingLogger();
    const gravatar = new GravatarProvider({ enabled: () => true, size: 5000 });
    const svc = new AvatarService([gravatar], store, http, logger);
    const url = gravatar.urlFor('ada@example.com');
    expect(url).toContain('s=2048');
    http.route(url, { status: 404 });
    expect((await svc.resolve(ada)).ok && store.version(`avatars/gravatar/${adaHash}`)).toBe(1);
    const bob = { name: 'Bob', email: 'bob@example.com' };
    http.route(gravatar.urlFor(bob.email), { status: 503 });
    const r1 = await svc.resolve(bob);
    expect(r1.ok && r1.value.kind).toBe('initials');
    expect(store.version(`avatars/gravatar/${sha256Hex('bob@example.com')}`)).toBeNull();
    const eve = { name: 'Eve', email: 'eve@example.com' };
    http.route(gravatar.urlFor(eve.email), { error: 'Io' });
    const r2 = await svc.resolve(eve);
    expect(r2.ok && r2.value.kind).toBe('initials');
    expect(logger.messages('debug')).toContain('avatar provider failed');
  });

  it('remembered answers expire after the TTL when a clock is given', async () => {
    const clock = new FakeClock();
    const http = new FakeHttpClient();
    http.route(adaUrl, { status: 404 });
    const store = new InMemoryDocumentStore();
    const gravatar = new GravatarProvider({ enabled: () => true, clock, ttlMs: 1000 });
    await new AvatarService([gravatar], store, http).resolve(ada);
    await clock.advance(500);
    await new AvatarService([gravatar], store, http).resolve(ada);
    expect(http.requests).toHaveLength(1);
    http.route(adaUrl, { status: 200 });
    await clock.advance(600);
    const r = await new AvatarService([gravatar], store, http).resolve(ada);
    expect(r.ok && r.value.kind).toBe('image');
    expect(http.requests).toHaveLength(2);
    expect(store.version(`avatars/gravatar/${adaHash}`)).toBe(2);
  });

  it('ignores corrupt remembered documents and identities without an email', async () => {
    const http = new FakeHttpClient();
    http.route(adaUrl, { status: 200 });
    const store = new InMemoryDocumentStore();
    store.seedRaw(`avatars/gravatar/${adaHash}`, '{"v":2}');
    const svc = new AvatarService([new GravatarProvider({ enabled: () => true })], store, http);
    expect((await svc.resolve(ada)).ok).toBe(true);
    expect(http.requests).toHaveLength(1);
    await svc.resolve({ name: 'No Mail', email: '' });
    await svc.resolve({ name: 'Bad Mail', email: 'not-an-email' });
    expect(http.requests).toHaveLength(1);
  });

  it('without an HTTP client Gravatar is skipped', async () => {
    const svc = new AvatarService(
      [new GravatarProvider({ enabled: () => true })],
      new InMemoryDocumentStore(),
    );
    expect((await svc.resolve(ada)).ok).toBe(true);
  });

  it('tries providers in order and shares concurrent resolutions', async () => {
    const gate = deferred<undefined>();
    let calls = 0;
    const slow: AvatarProvider = {
      id: 'slow',
      resolve: async (): AsyncResult<string | null> => {
        calls++;
        await gate.promise;
        return ok(null);
      },
    };
    const second: AvatarProvider = {
      id: 'host',
      resolve: () => Promise.resolve(ok('https://host.example/a.png')),
    };
    const svc = new AvatarService([slow, second], new InMemoryDocumentStore());
    const a = svc.resolve(ada);
    const b = svc.resolve(ada);
    gate.resolve(undefined);
    const [ra, rb] = await Promise.all([a, b]);
    expect(ra).toEqual(rb);
    expect(ra.ok && ra.value).toMatchObject({ kind: 'image', provider: 'host' });
    expect(calls).toBe(1);
  });

  it('hands the caller’s priority and timeout to providers (background by default)', async () => {
    const seen: (CallOptions | undefined)[] = [];
    const probe: AvatarProvider = {
      id: 'probe',
      resolve: (_identity, _ctx, o): AsyncResult<string | null> => {
        seen.push(o);
        return Promise.resolve(ok(null));
      },
    };
    const svc = new AvatarService([probe], new InMemoryDocumentStore());
    await svc.resolve(ada);
    await svc.resolve(
      { name: 'Bob', email: 'bob@example.com' },
      { priority: 'visible', timeoutMs: 250 },
    );
    expect(seen[0]).toMatchObject({ priority: 'background' });
    expect(seen[0]?.timeoutMs).toBeUndefined();
    expect(seen[0]?.signal).toBeInstanceOf(AbortSignal);
    expect(seen[1]).toMatchObject({ priority: 'visible', timeoutMs: 250 });
  });

  it('cancellation reaches the caller', async () => {
    const svc = new AvatarService(
      [
        {
          id: 'never',
          resolve: (_i, _c, o): AsyncResult<string | null> =>
            new Promise((resolve) => {
              o?.signal?.addEventListener('abort', () => {
                resolve(err(AppError.cancelled()));
              });
            }),
        },
      ],
      new InMemoryDocumentStore(),
    );
    const c = new AbortController();
    const p = svc.resolve(ada, { signal: c.signal });
    c.abort();
    expect(await p).toMatchObject({ ok: false, error: { code: 'Cancelled' } });
    expect(await svc.resolve(ada, { signal: c.signal })).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });
});
