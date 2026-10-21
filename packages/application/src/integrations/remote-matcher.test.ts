import { describe, expect, it } from 'vitest';

import { secret } from '@git-averse/kernel';

import { FakeRepo } from './__fixtures__/fake-repo.js';
import { codeOf, must } from './__fixtures__/fakes.js';
import { annToken, bobToken, harness } from './__fixtures__/harness.js';
import { RemoteMatcher } from './remote-matcher.js';

describe('RemoteMatcher (F-111)', () => {
  it('matches hosted remotes in config order with the right account per owner', async () => {
    const h = harness();
    must(await h.accounts.connect({ providerId: 'fake', token: annToken }));
    must(await h.accounts.connect({ providerId: 'fake', token: bobToken, owners: ['bobcorp'] }));
    const repo = new FakeRepo()
      .addRemote('origin', 'https://fake.example/acme/app.git')
      .addRemote('work', 'git@fake.example:bobcorp/app.git')
      .addRemote('local', '/srv/git/app.git')
      .addRemote('other', 'https://unknown.example/a/b.git');
    repo.remotes.push({
      name: 'pushonly',
      fetchUrl: null,
      pushUrls: ['https://fake.example/acme/push.git'],
      fetchRefspecs: [],
      credentialsInUrl: false,
    });
    repo.remotes.push({
      name: 'empty',
      fetchUrl: null,
      pushUrls: [],
      fetchRefspecs: [],
      credentialsInUrl: false,
    });
    const m = new RemoteMatcher({
      registry: h.registry,
      accounts: h.accounts,
      remotes: repo.deps.remoteList,
    });
    const all = must(await m.match(repo.session));
    expect(all.map((r) => [r.remote, r.account?.login, `${r.repo.owner}/${r.repo.name}`])).toEqual([
      ['origin', 'ann', 'acme/app'],
      ['work', 'bob', 'bobcorp/app'],
      ['pushonly', 'ann', 'acme/push'],
    ]);
    expect(all[0]?.providerId).toBe('fake');
    expect(must(await m.primary(repo.session)).remote).toBe('origin');
    expect(must(await m.primary(repo.session, 'work')).remote).toBe('work');
    expect(
      must(await m.remoteFor(repo.session, { host: 'fake.example', owner: 'BOBCORP', name: 'App' }))
        ?.remote,
    ).toBe('work');
    expect(
      must(await m.remoteFor(repo.session, { host: 'fake.example', owner: 'x', name: 'y' })),
    ).toBeUndefined();
  });

  it('remoteFor prefers origin/upstream when several remotes point at one repository', async () => {
    const h = harness();
    const repo = new FakeRepo()
      .addRemote('a-mirror', 'git@fake.example:acme/app.git')
      .addRemote('upstream', 'https://fake.example/acme/app');
    const m = new RemoteMatcher({
      registry: h.registry,
      accounts: h.accounts,
      remotes: repo.deps.remoteList,
    });
    expect(
      must(await m.remoteFor(repo.session, { host: 'fake.example', owner: 'acme', name: 'app' }))
        ?.remote,
    ).toBe('upstream');
    expect(must(await m.primary(repo.session)).remote).toBe('upstream');
    const only = new FakeRepo().addRemote('zz', 'git@fake.example:acme/app.git');
    const m2 = new RemoteMatcher({
      registry: h.registry,
      accounts: h.accounts,
      remotes: only.deps.remoteList,
    });
    expect(must(await m2.primary(only.session)).remote).toBe('zz');
    expect(
      must(await m2.remoteFor(only.session, { host: 'fake.example', owner: 'acme', name: 'app' }))
        ?.remote,
    ).toBe('zz');
  });

  it('no hosted remote: primary is NotFound; errors of remotes and accounts pass through', async () => {
    const h = harness();
    const repo = new FakeRepo().addRemote('origin', '/local');
    const m = new RemoteMatcher({
      registry: h.registry,
      accounts: h.accounts,
      remotes: repo.deps.remoteList,
    });
    expect(codeOf(await m.primary(repo.session))).toBe('NotFound');
    h.store.failNext('read', 'Io');
    expect(codeOf(await m.match(repo.session))).toBe('Io');
    h.store.failNext('read', 'Io');
    expect(codeOf(await m.remoteFor(repo.session, { host: 'h', owner: 'o', name: 'n' }))).toBe(
      'Io',
    );
    h.store.failNext('read', 'Io');
    expect(codeOf(await m.primary(repo.session))).toBe('Io');
  });

  it('matchUrl resolves without I/O; credentials in URLs are ignored', () => {
    const h = harness();
    const m = new RemoteMatcher({
      registry: h.registry,
      accounts: h.accounts,
      remotes: new FakeRepo().deps.remoteList,
    });
    const r = m.matchUrl(
      'x',
      `https://user:${secret('fake-pw-in-url')}@fake.example/acme/app.git`,
      [],
    );
    expect(r?.repo).toEqual({ host: 'fake.example', owner: 'acme', name: 'app' });
    expect(r?.account).toBeNull();
    expect(m.matchUrl('x', 'not a url', [])).toBeUndefined();
  });
});
