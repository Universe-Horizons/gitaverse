/**
 * Contract of {@link RemotePort} (ADR-0003 layer C), written against local bare remotes only.
 * Suites see the port, the repository info and the git-fixtures `Repo` (ground truth through
 * real git); nothing here knows the implementation.
 */
import { join } from 'node:path';

import { expect, it } from 'vitest';

import type { RepositoryInfo } from '@git-averse/domain';
import type { IsolatedGitEnv, Repo } from '@git-averse/git-fixtures';
import { defineContract } from '@git-averse/testing';

import { expectErr, unwrap } from '../__fixtures__/fake-stack.js';
import type { RemotePort } from '../types.js';

/** What a binding's `make` returns. */
export interface RemoteSubject {
  readonly port: RemotePort;
  readonly info: RepositoryInfo;
  readonly repo: Repo;
  readonly env: IsolatedGitEnv;
  dispose(): Promise<void>;
}

const dec = new TextDecoder();
async function git(repo: Repo, args: readonly string[], cwd?: string): Promise<string> {
  return dec.decode((await repo.git(args, cwd === undefined ? {} : { cwd })).stdout).trim();
}

/** A second clone of `origin` that can push "someone else's" work. */
async function otherClone(repo: Repo): Promise<string> {
  const dir = `${repo.path}-other`;
  await repo.git(['clone', '-q', repo.remotes['origin'] ?? '', dir], {
    cwd: join(repo.path, '..'),
  });
  return dir;
}

export const remoteContract = defineContract<RemotePort, RemoteSubject>('RemotePort', (make) => {
  it('lists, adds, renames, re-points and removes remotes', async () => {
    const { port, info, repo } = await make('tracked-branch');
    const origin = repo.remotes['origin'] ?? '';
    expect(unwrap(await port.list(info))).toEqual([
      {
        name: 'origin',
        fetchUrl: origin,
        pushUrls: [],
        fetchRefspecs: ['+refs/heads/*:refs/remotes/origin/*'],
        credentialsInUrl: false,
      },
    ]);
    const added = unwrap(await port.add(info, { name: 'up.stream', url: origin, noTags: true }));
    expect(added).toMatchObject({ name: 'up.stream', fetchUrl: origin });
    expect(await git(repo, ['config', 'remote.up.stream.tagOpt'])).toBe('--no-tags');
    expectErr(await port.add(info, { name: 'origin', url: origin }), 'PreconditionFailed');
    const renamed = unwrap(await port.rename(info, 'up.stream', 'fork'));
    expect(renamed.fetchRefspecs).toEqual(['+refs/heads/*:refs/remotes/fork/*']);
    const pushTo = unwrap(await port.setUrl(info, 'fork', '/srv/push-here.git', { push: true }));
    expect(pushTo.pushUrls).toEqual(['/srv/push-here.git']);
    expect(unwrap(await port.setUrl(info, 'fork', 'https://example.com/fork.git')).fetchUrl).toBe(
      'https://example.com/fork.git',
    );
    unwrap(await port.remove(info, 'fork'));
    expect(unwrap(await port.list(info)).map((r) => r.name)).toEqual(['origin']);
    expectErr(await port.remove(info, 'fork'), 'NotFound');
    expectErr(await port.rename(info, 'nope', 'x'), 'NotFound');
  });

  it('ls-remote reports refs, HEAD symref and peeled tags', async () => {
    const { port, info, repo } = await make('tracked-branch');
    await repo.git(['tag', '-a', '-m', 'release', 'v1', 'HEAD~1']);
    await repo.git(['push', '-q', 'origin', 'v1']);
    const r = unwrap(await port.lsRemote(info, 'origin'));
    expect(r.head).toBe('refs/heads/main');
    const main = r.refs.find((x) => x.name === 'refs/heads/main');
    expect(main?.oid).toBe(repo.oid('b'));
    const tag = r.refs.find((x) => x.name === 'refs/tags/v1');
    expect(tag?.peeled).toBe(repo.oid('b'));
    const byUrl = unwrap(await port.lsRemote(null, repo.remotes['origin'] ?? '', { heads: true }));
    expect(byUrl.refs.map((x) => x.name)).toEqual(['refs/heads/main']);
    expectErr(await port.lsRemote(info, 'nope'), 'NotFound');
  });

  it('fetch updates remote-tracking refs, prunes and fetches tags', async () => {
    const { port, info, repo } = await make('tracked-branch');
    const other = await otherClone(repo);
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'theirs'], { cwd: other });
    await repo.git(['push', '-q', 'origin', 'main:refs/heads/new', 'main'], { cwd: other });
    await repo.git(['tag', 'lightweight'], { cwd: other });
    await repo.git(['push', '-q', 'origin', 'lightweight'], { cwd: other });
    const first = unwrap(await port.fetch(info, { remotes: ['origin'], tags: true }).result);
    const theirs = await git(repo, ['rev-parse', 'HEAD'], other);
    expect(first.updates).toEqual([
      { ref: 'refs/remotes/origin/main', kind: 'updated', from: repo.oid('b'), to: theirs },
      { ref: 'refs/remotes/origin/new', kind: 'created', from: null, to: theirs },
      { ref: 'refs/tags/lightweight', kind: 'created', from: null, to: theirs },
    ]);
    await repo.git(['push', '-q', 'origin', ':refs/heads/new'], { cwd: other });
    const second = unwrap(await port.fetch(info, { remotes: ['origin'], prune: true }).result);
    expect(second.updates).toEqual([
      { ref: 'refs/remotes/origin/new', kind: 'deleted', from: theirs, to: null },
    ]);
  });

  it('push creates, fast-forwards and deletes remote branches and tags', async () => {
    const { port, info, repo } = await make('tracked-branch');
    const created = unwrap(
      await port.push(info, { remote: 'origin', refspecs: ['feature', 'main'], setUpstream: true })
        .result,
    );
    expect(created.updates.map((u) => [u.dst, u.status]).sort()).toEqual([
      ['refs/heads/feature', 'created'],
      ['refs/heads/main', 'fastForward'],
    ]);
    expect(await git(repo, ['config', 'branch.feature.remote'])).toBe('origin');
    await repo.git(['tag', 'v2']);
    const tags = unwrap(
      await port.push(info, { remote: 'origin', refspecs: [], tags: true }).result,
    );
    expect(tags.updates.find((u) => u.dst === 'refs/tags/v2')?.status).toBe('created');
    const deleted = unwrap(
      await port.push(info, {
        remote: 'origin',
        refspecs: ['feature', 'refs/tags/v2'],
        delete: true,
      }).result,
    );
    expect(deleted.updates.map((u) => u.status)).toEqual(['deleted', 'deleted']);
    expect(await git(repo, ['ls-remote', 'origin', 'feature', 'v2'])).toBe('');
  });

  it('push: non-fast-forward, then a stale lease is StaleInfo and a fresh lease wins', async () => {
    const { port, info, repo } = await make('tracked-branch');
    const other = await otherClone(repo);
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'theirs'], { cwd: other });
    await repo.git(['push', '-q', 'origin', 'main'], { cwd: other });
    const nonFf = expectErr(
      await port.push(info, { remote: 'origin', refspecs: ['main'] }).result,
      'NonFastForward',
    );
    expect(nonFf.details['rejected']).toEqual(['refs/heads/main']);
    // Our tracking ref is stale (we never fetched theirs): the lease must refuse.
    expectErr(
      await port.push(info, { remote: 'origin', refspecs: ['main'], forceWithLease: true }).result,
      'StaleInfo',
    );
    const theirs = await git(repo, ['rev-parse', 'HEAD'], other);
    const forced = unwrap(
      await port.push(info, {
        remote: 'origin',
        refspecs: ['main'],
        forceWithLease: [{ ref: 'refs/heads/main', expect: theirs as never }],
      }).result,
    );
    expect(forced.updates[0]?.status).toBe('forced');
    expect(await git(repo, ['ls-remote', 'origin', 'refs/heads/main'])).toContain(repo.oid('c'));
  });

  it('clone copies a repository and reports its kinds', async () => {
    const { port, repo } = await make('tracked-branch');
    const dest = `${repo.path}-cloned`;
    const r = unwrap(await port.clone(repo.remotes['origin'] ?? '', dest).result);
    expect(r).toEqual({ path: dest, kinds: ['full'] });
    expect(await git(repo, ['rev-parse', 'HEAD'], dest)).toBe(repo.oid('b'));
    expectErr(await port.clone(repo.remotes['origin'] ?? '', dest).result, 'PreconditionFailed');
  });
});
