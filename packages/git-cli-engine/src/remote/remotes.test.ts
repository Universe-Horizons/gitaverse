import { describe, expect, it } from 'vitest';

import { REDACTED } from '@git-averse/kernel';

import { expectErr, fakeStack, unwrap } from './__fixtures__/fake-stack.js';
import { parseRemoteConfig } from './remotes.js';

const enc = new TextEncoder();
const configOut = (pairs: [string, string][]): string =>
  pairs.map(([k, v]) => `${k}\n${v}\0`).join('');

const originConfig = configOut([
  ['remote.origin.url', 'https://example.com/team/repo.git'],
  ['remote.origin.fetch', '+refs/heads/*:refs/remotes/origin/*'],
]);

describe('parseRemoteConfig', () => {
  it('groups keys by remote in first-appearance order (dotted names, push URLs, refspecs)', () => {
    const remotes = parseRemoteConfig(
      enc.encode(
        configOut([
          ['remote.origin.url', 'git@example.com:team/repo.git'],
          ['remote.origin.fetch', '+refs/heads/*:refs/remotes/origin/*'],
          ['remote.my.fork.url', '/srv/fork.git'],
          ['remote.my.fork.pushurl', '/srv/push-a.git'],
          ['remote.my.fork.pushurl', '/srv/push-b.git'],
          ['remote.origin.fetch', '+refs/tags/*:refs/tags/*'],
          ['remote.origin.URL', 'ignored-second-url'],
          ['remote.push-only.pushurl', 'https://u:p4ss@example.com/x.git'],
          ['remote.settings-only.prune', 'true'],
          ['remote.noval', ''],
          ['other.key', 'x'],
        ]),
      ),
    );
    expect(remotes).toEqual([
      {
        name: 'origin',
        fetchUrl: 'git@example.com:team/repo.git',
        pushUrls: [],
        fetchRefspecs: ['+refs/heads/*:refs/remotes/origin/*', '+refs/tags/*:refs/tags/*'],
        credentialsInUrl: false,
      },
      {
        name: 'my.fork',
        fetchUrl: '/srv/fork.git',
        pushUrls: ['/srv/push-a.git', '/srv/push-b.git'],
        fetchRefspecs: [],
        credentialsInUrl: false,
      },
      {
        name: 'push-only',
        fetchUrl: null,
        pushUrls: [`https://u:${REDACTED}@example.com/x.git`],
        fetchRefspecs: [],
        credentialsInUrl: true,
      },
    ]);
  });

  it('flags and redacts credentials in the fetch URL', () => {
    const [r] = parseRemoteConfig(
      enc.encode(configOut([['remote.o.url', 'https://bot:t0k3n@h/r.git']])),
    );
    expect(r).toMatchObject({
      fetchUrl: `https://bot:${REDACTED}@h/r.git`,
      credentialsInUrl: true,
    });
    expect(JSON.stringify(r)).not.toContain('t0k3n');
  });

  it('handles empty output and a record without a newline', () => {
    expect(parseRemoteConfig(new Uint8Array())).toEqual([]);
    expect(parseRemoteConfig(enc.encode('remote.x.url\0'))).toEqual([
      { name: 'x', fetchUrl: '', pushUrls: [], fetchRefspecs: [], credentialsInUrl: false },
    ]);
  });
});

describe('RemotesCli', () => {
  it('list: reads remote.* config (read-only) and maps exit 1 to no remotes', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).stdout(originConfig);
    s.spawner.on(['config']).exit(1);
    const first = unwrap(await s.remote.list(s.repo));
    expect(first.map((r) => r.name)).toEqual(['origin']);
    expect(unwrap(await s.remote.list(s.repo))).toEqual([]);
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'config',
      '-z',
      '--get-regexp',
      '--end-of-options',
      '^remote\\.',
    ]);
    expect(s.envOf(0)['GIT_OPTIONAL_LOCKS']).toBe('0');
  });

  it('add: validates, runs remote add (with --no-tags) and returns the new remote', async () => {
    const s = fakeStack();
    s.spawner.on(['remote', 'add']).exit(0);
    s.spawner.on(['config']).stdout(originConfig);
    const r = unwrap(
      await s.remote.add(s.repo, {
        name: 'origin',
        url: 'https://example.com/team/repo.git',
        noTags: true,
      }),
    );
    expect(r.name).toBe('origin');
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'remote',
      'add',
      '--no-tags',
      '--end-of-options',
      'origin',
      'https://example.com/team/repo.git',
    ]);
  });

  it('add: refuses invalid names and URLs without running git', async () => {
    const s = fakeStack();
    expectErr(await s.remote.add(s.repo, { name: '-x', url: '/r.git' }), 'InvalidArgument');
    expectErr(await s.remote.add(s.repo, { name: 'o', url: 'ext::sh -c id' }), 'InvalidArgument');
    expectErr(
      await s.remote.add(s.repo, { name: 'o', url: 'https://u:p@h/r.git' }),
      'InvalidArgument',
    );
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('add: an existing remote is PreconditionFailed/alreadyExists', async () => {
    const s = fakeStack();
    s.spawner.on(['remote', 'add']).stderr('error: remote origin already exists.\n').exit(3);
    const e = expectErr(
      await s.remote.add(s.repo, { name: 'origin', url: '/r.git' }),
      'PreconditionFailed',
    );
    expect(e.details['reason']).toBe('alreadyExists');
  });

  it('remove: runs remote remove; a missing remote is NotFound', async () => {
    const s = fakeStack();
    s.spawner.on(['remote', 'remove']).exit(0);
    s.spawner.on(['remote', 'remove']).stderr("error: No such remote: 'gone'\n").exit(2);
    unwrap(await s.remote.remove(s.repo, 'origin'));
    expectErr(await s.remote.remove(s.repo, 'gone'), 'NotFound');
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'remote',
      'remove',
      '--end-of-options',
      'origin',
    ]);
    expectErr(await s.remote.remove(s.repo, 'bad name'), 'InvalidArgument');
  });

  it('rename: runs remote rename and reads the renamed remote back', async () => {
    const s = fakeStack();
    s.spawner.on(['remote', 'rename']).exit(0);
    s.spawner.on(['config']).stdout(configOut([['remote.upstream.url', '/r.git']]));
    const r = unwrap(await s.remote.rename(s.repo, 'origin', 'upstream'));
    expect(r).toMatchObject({ name: 'upstream', fetchUrl: '/r.git' });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'remote',
      'rename',
      '--no-progress',
      '--end-of-options',
      'origin',
      'upstream',
    ]);
    expectErr(await s.remote.rename(s.repo, 'origin', 'a..b'), 'InvalidArgument');
    expectErr(await s.remote.rename(s.repo, '', 'x'), 'InvalidArgument');
  });

  it('setUrl: fetch and push URLs; NotFound when the remote vanished meanwhile', async () => {
    const s = fakeStack();
    s.spawner.on(['remote', 'set-url']).exit(0).times(2);
    s.spawner.on(['config']).stdout(configOut([['remote.origin.url', '/new.git']]));
    s.spawner.on(['config']).exit(1);
    expect(unwrap(await s.remote.setUrl(s.repo, 'origin', '/new.git')).fetchUrl).toBe('/new.git');
    expectErr(await s.remote.setUrl(s.repo, 'origin', '/push.git', { push: true }), 'NotFound');
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'remote',
      'set-url',
      '--end-of-options',
      'origin',
      '/new.git',
    ]);
    expect(s.argvs()[2]).toEqual([
      '--literal-pathspecs',
      'remote',
      'set-url',
      '--push',
      '--end-of-options',
      'origin',
      '/push.git',
    ]);
    expectErr(await s.remote.setUrl(s.repo, 'x y', '/a'), 'InvalidArgument');
    expectErr(await s.remote.setUrl(s.repo, 'origin', 'fd::3'), 'InvalidArgument');
  });

  it('local commands are not killed by an abort once running and refuse a pre-aborted call', async () => {
    const s = fakeStack();
    const controller = new AbortController();
    controller.abort();
    expectErr(await s.remote.list(s.repo, { signal: controller.signal }), 'Cancelled');
    expectErr(await s.remote.remove(s.repo, 'origin', { signal: controller.signal }), 'Cancelled');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('propagates config failures of add/list', async () => {
    const s = fakeStack();
    s.spawner.on(['remote', 'add']).exit(0);
    s.spawner.on(['config']).stderr('fatal: bad config line 1\n').exit(128);
    expectErr(await s.remote.add(s.repo, { name: 'o', url: '/r.git' }), 'GitFailed');
  });
});
