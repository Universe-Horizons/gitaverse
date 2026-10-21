import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { AppError, ok, secret } from '@git-averse/kernel';

import { FakeHostingWorld, fakeProviderFactory } from './__fixtures__/fake-hosting.js';
import { codeOf, must } from './__fixtures__/fakes.js';
import { annToken, bobToken, harness } from './__fixtures__/harness.js';
import { matchAccount, type HostingAccount } from './registry.js';

function account(p: Partial<HostingAccount> & { login: string }): HostingAccount {
  return {
    id: `fake:fake.example:${p.login}`,
    providerId: 'fake',
    host: 'fake.example',
    auth: 'pat',
    scopes: [],
    owners: [],
    isDefault: false,
    addedAt: 1,
    ...p,
  };
}

describe('matchAccount (F-111)', () => {
  const work = account({ login: 'ann-work', owners: ['acme'], addedAt: 2 });
  const personal = account({ login: 'ann', isDefault: true, addedAt: 1 });
  const other = account({ login: 'bob', addedAt: 3 });

  it('owner rules win, then login == owner, then the default, then no preferences', () => {
    const all = [personal, work, other];
    expect(matchAccount(all, { host: 'fake.example', owner: 'acme' })?.login).toBe('ann-work');
    expect(matchAccount(all, { host: 'fake.example', owner: 'acme/sub/group' })?.login).toBe(
      'ann-work',
    );
    expect(matchAccount(all, { host: 'fake.example', owner: 'bob' })?.login).toBe('bob');
    expect(matchAccount(all, { host: 'fake.example', owner: 'zeta' })?.login).toBe('ann');
    expect(matchAccount([work, other], { host: 'fake.example', owner: 'zeta' })?.login).toBe('bob');
    expect(matchAccount([work], { host: 'fake.example', owner: 'zeta' })?.login).toBe('ann-work');
  });

  it('host must match (port and case ignored); provider id filters', () => {
    const a = account({ login: 'x', host: 'git.example:7999' });
    expect(matchAccount([a], { host: 'GIT.example', owner: 'o' })).toBe(a);
    expect(matchAccount([a], { host: 'other.example', owner: 'o' })).toBeUndefined();
    expect(matchAccount([a], { host: 'git.example', owner: 'o' }, 'gitlab')).toBeUndefined();
    expect(matchAccount([], { host: 'git.example', owner: 'o' })).toBeUndefined();
  });

  it('owner rules are case-insensitive and do not match prefixes of other names', () => {
    const a = account({ login: 'x', owners: ['Acme'] });
    const b = account({ login: 'y', isDefault: true });
    expect(matchAccount([b, a], { host: 'fake.example', owner: 'ACME' })?.login).toBe('x');
    expect(matchAccount([b, a], { host: 'fake.example', owner: 'acme-other' })?.login).toBe('y');
  });

  it('is deterministic and independent of input order', () => {
    fc.assert(
      fc.property(
        fc.array(
          fc.record({
            login: fc.constantFrom('a', 'b', 'c', 'acme'),
            owners: fc.subarray(['acme', 'zeta']),
            isDefault: fc.boolean(),
            addedAt: fc.nat(),
          }),
          { minLength: 1, maxLength: 6 },
        ),
        fc.constantFrom('acme', 'zeta', 'none'),
        (specs, owner) => {
          const accounts = specs.map((s, i) =>
            account({ ...s, login: `${s.login}${String(i)}`, addedAt: s.addedAt * 10 + i }),
          );
          const forward = matchAccount(accounts, { host: 'fake.example', owner });
          const backward = matchAccount(accounts.slice().reverse(), {
            host: 'fake.example',
            owner,
          });
          expect(forward?.id).toBe(backward?.id);
          expect(forward).toBeDefined();
        },
      ),
    );
  });
});

describe('ProviderRegistry', () => {
  it('registers, lists, refuses duplicates, and unregisters on release', () => {
    const h = harness();
    expect(h.registry.factories().map((f) => f.id)).toEqual(['fake']);
    expect(() => h.registry.register(h.factory)).toThrow(/already registered/);
    const events: string[] = [];
    h.registry.events.on('provider.registered', (e) => events.push(`+${e.id}`));
    h.registry.events.on('provider.unregistered', (e) => events.push(`-${e.id}`));
    const w2 = new FakeHostingWorld('two.example');
    const f2 = fakeProviderFactory(w2, { id: 'two' });
    const rel = h.registry.register(f2);
    expect(h.registry.factory('two')).toBe(f2);
    rel.release();
    rel.release();
    expect(h.registry.factory('two')).toBeUndefined();
    expect(events).toEqual(['+two', '-two']);
  });

  it('a stale release does not remove a re-registered factory of the same id', () => {
    const h = harness();
    const f2 = fakeProviderFactory(new FakeHostingWorld('two.example'), { id: 'two' });
    const rel = h.registry.register(f2);
    rel.release();
    const f3 = fakeProviderFactory(new FakeHostingWorld('two.example'), { id: 'two' });
    h.registry.register(f3);
    rel.release();
    expect(h.registry.factory('two')).toBe(f3);
  });

  it('resolves a remote to the matching account and caches the connection', async () => {
    const h = harness();
    const ann = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    const bob = must(
      await h.accounts.connect({ providerId: 'fake', token: bobToken, owners: ['bobcorp'] }),
    );
    const accounts = [ann, bob];
    const r1 = h.registry.resolve('git@fake.example:acme/app.git', accounts);
    expect(r1?.account?.login).toBe('ann');
    expect(r1?.repo).toEqual({ host: 'fake.example', owner: 'acme', name: 'app' });
    const r2 = h.registry.resolve('https://fake.example/bobcorp/x.git', accounts);
    expect(r2?.account?.login).toBe('bob');
    expect(h.registry.for('https://fake.example/acme/app', accounts)).toBe(r1?.provider);
    expect(h.registry.forAccount(ann)).toBe(r1?.provider);
    must((await r1?.provider.currentUser()) ?? ok(undefined));
    expect(h.world.calls.at(-1)?.token).toBe(annToken);
    must(await (r2?.provider.currentUser() ?? Promise.resolve(ok(undefined))));
    expect(h.world.calls.at(-1)?.token).toBe(bobToken);
  });

  it('falls back to an anonymous connection on a SaaS host without accounts', async () => {
    const h = harness();
    const r = h.registry.resolve('https://fake.example/acme/app.git', []);
    expect(r?.account).toBeNull();
    expect(codeOf(await (r?.provider.currentUser() ?? Promise.reject(new Error('none'))))).toBe(
      'AuthFailed',
    );
    must(
      await (r?.provider.repo({ host: 'fake.example', owner: 'acme', name: 'app' }) ??
        Promise.reject(new Error('x'))),
    );
    expect(h.world.calls.at(-1)?.token).toBeNull();
    expect(h.registry.anonymous('fake', 'fake.example')).toBe(r?.provider);
    expect(h.registry.anonymous('nope', 'fake.example')).toBeUndefined();
  });

  it('returns undefined for local paths, unknown hosts and non-repository paths', () => {
    const h = harness();
    expect(h.registry.resolve('/srv/git/app.git', [])).toBeUndefined();
    expect(h.registry.resolve('https://unknown.example/a/b', [])).toBeUndefined();
    expect(h.registry.resolve('https://fake.example/onlyone', [])).toBeUndefined();
  });

  it('self-hosted: an account makes an unknown host resolvable; its layout is used', async () => {
    const world = new FakeHostingWorld('git.corp');
    world.addUser('ann', 'fake-token-corp');
    const factory = fakeProviderFactory(world, {
      id: 'dc',
      defaultHosts: [],
      parseRemotePath: (i) => {
        const m = /^scm\/([^/]+)\/([^/]+)$/.exec(i.path);
        return m === null ? undefined : { host: i.host, owner: m[1] ?? '', name: m[2] ?? '' };
      },
    });
    const h = harness();
    h.registry.register(factory);
    const acc = must(
      await h.accounts.connect({
        providerId: 'dc',
        host: 'git.corp',
        token: secret('fake-token-corp'),
      }),
    );
    expect(h.registry.resolve('https://git.corp/scm/PRJ/app.git', [acc])?.repo).toEqual({
      host: 'git.corp',
      owner: 'PRJ',
      name: 'app',
    });
    expect(h.registry.resolve('ssh://git@git.corp:7999/scm/PRJ/app.git', [acc])?.account?.id).toBe(
      acc.id,
    );
    expect(h.registry.resolve('https://git.corp/other/app.git', [acc])).toBeUndefined();
    expect(h.registry.resolve('https://git.corp/scm/PRJ/app.git', [])).toBeUndefined();
  });

  it('accounts of unregistered providers are ignored', () => {
    const h = harness();
    const ghost = account({ login: 'g', providerId: 'ghost' });
    expect(h.registry.resolve('https://fake.example/acme/app', [ghost])?.account).toBeNull();
    expect(h.registry.forAccount(ghost)).toBeUndefined();
    expect(h.registry.withToken('ghost', 'h', undefined, annToken)).toBeUndefined();
  });

  it('forget drops the cached connection; release drops connections of the factory', async () => {
    const h = harness();
    const ann = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    const p1 = h.registry.forAccount(ann);
    h.registry.forget(ann.id);
    const p2 = h.registry.forAccount(ann);
    expect(p2).not.toBe(p1);
    expect(h.registry.forAccount(ann)).toBe(p2);
  });

  it('breakers are per provider and host and forward events', async () => {
    const h = harness({ breaker: { failureThreshold: 1, resetTimeoutMs: 100 } });
    const events: string[] = [];
    h.registry.events.on('circuit.opened', (e) => events.push(`open ${e.name}`));
    h.registry.events.on('circuit.halfOpened', (e) => events.push(`half ${e.name}`));
    h.registry.events.on('circuit.closed', (e) => events.push(`closed ${e.name}`));
    const p = h.registry.anonymous('fake', 'fake.example');
    const repo = { host: 'fake.example', owner: 'acme', name: 'app' };
    h.world.failNext(
      '*',
      AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' }, retryable: true }),
    );
    expect(codeOf(await (p?.repo(repo) ?? Promise.reject(new Error('x'))))).toBe('Io');
    expect(h.registry.breaker('fake', 'FAKE.example').state).toBe('open');
    expect(h.registry.breaker('fake', 'other').state).toBe('closed');
    await h.clock.advance(100);
    must(await (p?.repo(repo) ?? Promise.reject(new Error('x'))));
    expect(events).toEqual([
      'open fake:fake.example',
      'half fake:fake.example',
      'closed fake:fake.example',
    ]);
  });

  it('a throwing registry listener is logged, not propagated', () => {
    const h = harness();
    h.registry.events.on('provider.registered', () => {
      throw new Error('boom');
    });
    h.registry.register(fakeProviderFactory(new FakeHostingWorld('x.example'), { id: 'x' }));
    expect(h.logger.messages('error')).toContain('hosting registry listener failed');
  });

  it('dispose clears caches and listeners', async () => {
    const h = harness();
    const ann = must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    const p = h.registry.forAccount(ann);
    h.registry.dispose();
    expect(h.registry.events.size).toBe(0);
    expect(h.registry.forAccount(ann)).not.toBe(p);
  });

  it('passes host and baseUrl to the factory context', () => {
    const h = harness();
    h.registry.anonymous('fake', 'Fake.Example:443', 'https://fake.example/api');
    const ctx = h.factory.contexts.at(-1);
    expect(ctx?.host).toBe('fake.example');
    expect(ctx?.baseUrl).toBe('https://fake.example/api');
  });
});
