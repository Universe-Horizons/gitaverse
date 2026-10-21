/**
 * Integration tests (ADR-0003 layer I) of the remote engine against real git: local bare
 * remotes over paths and file:// URLs, a local `git daemon`, clone variants, push rejections,
 * kill-class cancellation (a slowed-down upload-pack), the stall watchdog and the lock policy.
 */
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  removeWithRetry,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import { drain, expectErr, unwrap } from './__fixtures__/fake-stack.js';
import { gitText, infoOf, intStack, type IntStack } from './__fixtures__/int-stack.js';
import { startGitDaemon, type LocalGitServer } from './__fixtures__/servers.js';

let env: IsolatedGitEnv;
let stack: IntStack;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await intStack(env);
});

afterAll(async () => {
  await env.dispose();
});

function files(n: number, salt: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (let i = 0; i < n; i++)
    out[`dir${String(i % 3)}/f${String(i)}.txt`] = `${salt} ${String(i)}\n`;
  return out;
}

/** A repository with three commits, a feature branch and a tag, pushed to a bare `origin`. */
async function upstream(): Promise<Repo> {
  return RepoFixture.in(env)
    .commit('a', { files: { 'README.md': 'a\n', ...files(12, 'one') } })
    .commit('b', { files: { 'src/main.ts': 'export {};\n', 'docs/guide.md': 'guide\n' } })
    .branch('feature', { at: 'b' })
    .commit('c', { files: { 'ünïcødé dir/fïlé.txt': 'x\r\ny\r\n' } })
    .tag('v1', { at: 'b', message: 'release' })
    .remote('origin')
    .build();
}

function originOf(repo: Repo): string {
  const p = repo.remotes['origin'];
  if (p === undefined) throw new Error('no origin');
  return p;
}

const fileUrl = (path: string): string => `file://${path}`;

describe('clone variants', () => {
  it('full clone over a path (unicode, spaces and CRLF content survive)', async () => {
    const repo = await upstream();
    const dest = join(dirname(repo.path), 'with space', 'ünï clone');
    const { result, events } = await drain(stack.remote.clone(originOf(repo), dest));
    expect(unwrap(result)).toEqual({ path: dest, kinds: ['full'] });
    expect(await gitText(repo, ['rev-parse', 'HEAD'], dest)).toBe(repo.oid('c'));
    expect(await gitText(repo, ['-c', 'core.quotepath=false', 'ls-files'], dest)).toContain(
      'ünïcødé dir/fïlé.txt',
    );
    expect(readFileSync(join(dest, 'ünïcødé dir', 'fïlé.txt'), 'utf8')).toBe('x\r\ny\r\n');
    expect(events.some((e) => e.kind === 'message')).toBe(true);
  });

  it('streams real progress over the file transport', async () => {
    const repo = await upstream();
    const { result, events } = await drain(
      stack.remote.clone(fileUrl(originOf(repo)), `${repo.path}-p`),
    );
    unwrap(result);
    const phases = new Set(events.flatMap((e) => (e.kind === 'progress' ? [e.phase] : [])));
    expect(phases.has('receiving')).toBe(true);
    expect(events.some((e) => e.kind === 'progress' && e.source === 'remote')).toBe(true);
  });

  it('shallow by depth: over file:// and over a local path (--no-local)', async () => {
    const repo = await upstream();
    for (const url of [fileUrl(originOf(repo)), originOf(repo)]) {
      const dest = mkdtempSync(join(dirname(repo.path), 'shallow-'));
      const r = unwrap(await stack.remote.clone(url, dest, { depth: 1 }).result);
      expect(r.kinds).toEqual(['shallow']);
      expect(await gitText(repo, ['rev-parse', '--is-shallow-repository'], dest)).toBe('true');
      expect(await gitText(repo, ['rev-list', '--count', 'HEAD'], dest)).toBe('1');
    }
  });

  it('shallow since a date', async () => {
    const repo = await upstream();
    const bTime = Number(await gitText(repo, ['log', '-1', '--format=%ct', repo.oid('b')]));
    const dest = `${repo.path}-since`;
    unwrap(
      await stack.remote.clone(fileUrl(originOf(repo)), dest, { since: bTime, singleBranch: true })
        .result,
    );
    expect(await gitText(repo, ['rev-list', '--count', 'HEAD'], dest)).toBe('2');
  });

  it('partial clones: blobless, treeless and blob size limit', async () => {
    const repo = await upstream();
    await repo.git(['config', 'uploadpack.allowFilter', 'true'], { cwd: originOf(repo) });
    for (const [filter, spec] of [
      ['blob:none', 'blob:none'],
      ['tree:0', 'tree:0'],
      [{ blobLimitBytes: 1024 }, 'blob:limit=1024'],
    ] as const) {
      const dest = mkdtempSync(join(dirname(repo.path), 'partial-'));
      const r = unwrap(await stack.remote.clone(fileUrl(originOf(repo)), dest, { filter }).result);
      expect(r.kinds).toEqual(['partial']);
      expect(await gitText(repo, ['config', 'remote.origin.partialclonefilter'], dest)).toBe(spec);
      expect(await gitText(repo, ['config', 'remote.origin.promisor'], dest)).toBe('true');
    }
  });

  it('sparse cone clone checks out only the chosen directories (blobless)', async () => {
    const repo = await upstream();
    await repo.git(['config', 'uploadpack.allowFilter', 'true'], { cwd: originOf(repo) });
    const dest = `${repo.path}-sparse`;
    const r = unwrap(
      await stack.remote.clone(fileUrl(originOf(repo)), dest, {
        sparsePaths: ['src', '/ünïcødé dir/'],
        filter: 'blob:none',
      }).result,
    );
    expect(r.kinds).toEqual(['partial', 'sparse']);
    expect(existsSync(join(dest, 'src', 'main.ts'))).toBe(true);
    expect(existsSync(join(dest, 'ünïcødé dir', 'fïlé.txt'))).toBe(true);
    expect(existsSync(join(dest, 'README.md'))).toBe(true);
    expect(existsSync(join(dest, 'docs'))).toBe(false);
    expect(existsSync(join(dest, 'dir0'))).toBe(false);
    expect(
      (await gitText(repo, ['-c', 'core.quotepath=false', 'sparse-checkout', 'list'], dest)).split(
        '\n',
      ),
    ).toEqual(['src', 'ünïcødé dir']);
  });

  it('single branch, named branch, custom origin, no tags, no checkout', async () => {
    const repo = await upstream();
    const dest = `${repo.path}-opts`;
    unwrap(
      await stack.remote.clone(originOf(repo), dest, {
        branch: 'feature',
        singleBranch: true,
        origin: 'upstream',
        noTags: true,
        noCheckout: true,
      }).result,
    );
    expect(await gitText(repo, ['for-each-ref', '--format=%(refname)'], dest)).toBe(
      ['refs/heads/feature', 'refs/remotes/upstream/feature'].join('\n'),
    );
    expect(existsSync(join(dest, 'README.md'))).toBe(false);
  });

  it('bare clone', async () => {
    const repo = await upstream();
    const dest = `${repo.path}-bare.git`;
    expect(
      unwrap(await stack.remote.clone(originOf(repo), dest, { bare: true }).result).kinds,
    ).toEqual(['full', 'bare']);
    expect(await gitText(repo, ['rev-parse', '--is-bare-repository'], dest)).toBe('true');
  });

  it('recurses into submodules', async () => {
    const sub = RepoFixture.in(env)
      .commit('s', { files: { 'lib.txt': 'lib\n' } })
      .remote('origin');
    const subRepo = await sub.build();
    const superRepo = await RepoFixture.in(env)
      .commit('root', { files: { 'a.txt': 'a\n' } })
      .exec(['submodule', 'add', '-q', originOf(subRepo), 'vendor/lib'])
      .exec(['commit', '-q', '-m', 'add submodule'])
      .remote('origin')
      .build();
    const dest = `${superRepo.path}-recursive`;
    unwrap(await stack.remote.clone(originOf(superRepo), dest, { recurseSubmodules: true }).result);
    expect(existsSync(join(dest, 'vendor', 'lib', 'lib.txt'))).toBe(true);
  });

  it('clone into an existing empty directory; a missing source fails and leaves nothing', async () => {
    const repo = await upstream();
    const empty = mkdtempSync(join(dirname(repo.path), 'empty-'));
    unwrap(await stack.remote.clone(originOf(repo), empty).result);
    const missing = join(dirname(repo.path), 'nowhere.git');
    const dest = `${repo.path}-fail`;
    expectErr(await stack.remote.clone(missing, dest).result, 'NotFound');
    expect(existsSync(dest)).toBe(false);
    const empty2 = mkdtempSync(join(dirname(repo.path), 'empty2-'));
    expectErr(await stack.remote.clone(missing, empty2).result, 'NotFound');
    expect(readdirSync(empty2)).toEqual([]);
  });

  it('lfsSkipSmudge clones normally without git-lfs installed', async () => {
    const repo = await upstream();
    unwrap(
      await stack.remote.clone(originOf(repo), `${repo.path}-lfs`, { lfsSkipSmudge: true }).result,
    );
  });
});

describe('SSH login URLs', () => {
  it('adds a remote with an ssh:// login name and custom port, and reads it back unredacted', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'ssh-login');
    const url = 'ssh://git@scm.example.test:7999/prj/app.git';
    unwrap(await stack.remote.add(info, { name: 'dc', url }));
    const dc = unwrap(await stack.remote.list(info)).find((r) => r.name === 'dc');
    expect(dc?.fetchUrl).toBe(url);
    const stored = await repo.git(['config', '--get', 'remote.dc.url']);
    expect(Buffer.from(stored.stdout).toString('utf8').trim()).toBe(url);
    expectErr(
      await stack.remote.add(info, { name: 'dc2', url: 'ssh://git:pw@scm.example.test/x.git' }),
      'InvalidArgument',
    );
  });
});

describe('fetch', () => {
  it('fetches several remotes, all remotes, explicit refspecs and deepens a shallow clone', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'fetch-multi');
    unwrap(await stack.remote.add(info, { name: 'mirror', url: originOf(repo) }));
    const multi = unwrap(await stack.remote.fetch(info, { remotes: ['origin', 'mirror'] }).result);
    expect(multi.updates.map((u) => u.ref)).toEqual([
      'refs/remotes/mirror/feature',
      'refs/remotes/mirror/main',
    ]);
    expect(unwrap(await stack.remote.fetch(info, { remotes: 'all' }).result).updates).toEqual([]);
    const custom = unwrap(
      await stack.remote.fetch(info, {
        remotes: ['origin'],
        refspecs: ['+refs/heads/*:refs/custom/*'],
      }).result,
    );
    expect(custom.updates.map((u) => u.ref)).toEqual(['refs/custom/feature', 'refs/custom/main']);

    const dest = `${repo.path}-deepen`;
    unwrap(await stack.remote.clone(fileUrl(originOf(repo)), dest, { depth: 1 }).result);
    const shallowInfo = {
      ...infoOf(
        { ...repo, path: dest, gitDir: join(dest, '.git'), commonDir: join(dest, '.git') },
        'deepen',
      ),
    };
    unwrap(await stack.remote.fetch(shallowInfo, { remotes: ['origin'], depth: 2 }).result);
    expect(await gitText(repo, ['rev-list', '--count', 'HEAD'], dest)).toBe('2');
    unwrap(await stack.remote.fetch(shallowInfo, { remotes: ['origin'], unshallow: true }).result);
    expect(await gitText(repo, ['rev-parse', '--is-shallow-repository'], dest)).toBe('false');
  });

  it('prune-tags removes local tags that are gone upstream', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'prune-tags');
    await repo.git(['push', '-q', 'origin', ':refs/tags/v1']);
    const r = unwrap(
      await stack.remote.fetch(info, { remotes: ['origin'], pruneTags: true }).result,
    );
    expect(r.updates.map((u) => [u.ref, u.kind])).toEqual([['refs/tags/v1', 'deleted']]);
  });

  it('unknown remote and missing repository are NotFound', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'fetch-missing');
    expectErr(await stack.remote.fetch(info, { remotes: ['nope'] }).result, 'NotFound');
    unwrap(await stack.remote.setUrl(info, 'origin', join(dirname(repo.path), 'gone.git')));
    expectErr(await stack.remote.fetch(info, { remotes: ['origin'] }).result, 'NotFound');
  });

  it('closes cat-file pools first only under the configured policy', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'pools');
    unwrap(await stack.remote.fetch(info, { remotes: ['origin'] }).result);
    expect(stack.pools.disposed).not.toContain('pools');
    const always = await intStack(env, { poolDisposal: 'always' });
    unwrap(await always.remote.fetch(info, { remotes: ['origin'] }).result);
    expect(always.pools.disposed).toEqual(['pools']);
  });
});

describe('push', () => {
  it('a pre-receive hook rejection is HookRejected with per-ref details', async () => {
    const repo = await upstream();
    const hook = join(originOf(repo), 'hooks', 'pre-receive');
    writeFileSync(hook, '#!/bin/sh\necho "policy: no pushes today" >&2\nexit 1\n');
    chmodSync(hook, 0o755);
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'new']);
    const e = expectErr(
      await stack.remote.push(infoOf(repo, 'hook'), { remote: 'origin', refspecs: ['main'] })
        .result,
      'HookRejected',
    );
    expect(e.details['rejected']).toEqual(['refs/heads/main']);
  });

  it('atomic pushes all or nothing; non-atomic pushes the accepted refs (partial)', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'atomic');
    const other = `${repo.path}-o`;
    await repo.git(['clone', '-q', originOf(repo), other], { cwd: dirname(repo.path) });
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'theirs'], { cwd: other });
    await repo.git(['push', '-q', 'origin', 'main'], { cwd: other });
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'ours']);
    await repo.git(['branch', 'topic']);
    const atomic = expectErr(
      await stack.remote.push(info, { remote: 'origin', refspecs: ['main', 'topic'], atomic: true })
        .result,
      'NonFastForward',
    );
    expect(atomic.details['partial']).toBe(false);
    expect(await gitText(repo, ['ls-remote', 'origin', 'refs/heads/topic'])).toBe('');
    const partial = expectErr(
      await stack.remote.push(info, { remote: 'origin', refspecs: ['main', 'topic'] }).result,
      'NonFastForward',
    );
    expect(partial.details['partial']).toBe(true);
    expect(await gitText(repo, ['ls-remote', 'origin', 'refs/heads/topic'])).toContain(
      await gitText(repo, ['rev-parse', 'topic']),
    );
  });

  it('follow-tags pushes annotated tags reachable from the pushed commits', async () => {
    const repo = await upstream();
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'next']);
    await repo.git(['tag', '-a', '-m', 'two', 'v2']);
    const r = unwrap(
      await stack.remote.push(infoOf(repo, 'follow'), {
        remote: 'origin',
        refspecs: ['main'],
        followTags: true,
      }).result,
    );
    expect(r.updates.map((u) => u.dst).sort()).toEqual(['refs/heads/main', 'refs/tags/v2']);
  });

  it('a push to an unknown remote is NotFound; nonexistent local refspec is GitFailed', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'push-errors');
    expectErr(
      await stack.remote.push(info, { remote: 'nope', refspecs: ['main'] }).result,
      'NotFound',
    );
    expectErr(
      await stack.remote.push(info, { remote: 'origin', refspecs: ['no-such-branch'] }).result,
      'GitFailed',
    );
  });
});

describe('lsRemote and lfsStatus', () => {
  it('ls-remote with patterns; lfsStatus of a repository using LFS attributes', async () => {
    const repo = await upstream();
    const info = infoOf(repo, 'ls');
    const r = unwrap(await stack.remote.lsRemote(info, 'origin', { patterns: ['refs/tags/v*'] }));
    expect(r.refs.map((x) => x.name)).toEqual(['refs/tags/v1']);
    expect(unwrap(await stack.remote.lfsStatus(info))).toEqual({
      installed: false,
      tracked: false,
      patterns: [],
    });
    await repo.writeFile('.gitattributes', '*.psd filter=lfs diff=lfs merge=lfs -text\n');
    await repo.git(['config', 'filter.lfs.process', 'git-lfs filter-process']);
    expect(unwrap(await stack.remote.lfsStatus(info))).toEqual({
      installed: true,
      tracked: true,
      patterns: ['*.psd'],
    });
  });
});

describe('git daemon (git:// on 127.0.0.1)', () => {
  let daemon: LocalGitServer;
  let repo: Repo;

  beforeAll(async () => {
    repo = await upstream();
    daemon = await startGitDaemon({ git: env.git, root: dirname(originOf(repo)), env: env.env });
  });

  afterAll(async () => {
    await daemon.close();
  });

  it('ls-remote, clone and fetch over the git protocol', async () => {
    const url = `${daemon.url}/${originOf(repo).split('/').pop() ?? ''}`;
    const listed = unwrap(await stack.remote.lsRemote(null, url));
    expect(listed.refs.find((r) => r.name === 'refs/heads/main')?.oid).toBe(repo.oid('c'));
    const dest = `${repo.path}-daemon`;
    const { result, events } = await drain(stack.remote.clone(url, dest, { depth: 1 }));
    unwrap(result);
    expect(events.length).toBeGreaterThan(0);
    const info = infoOf(
      { ...repo, path: dest, gitDir: join(dest, '.git'), commonDir: join(dest, '.git') },
      'daemon',
    );
    unwrap(await stack.remote.fetch(info, { remotes: ['origin'], unshallow: true }).result);
    expect(await gitText(repo, ['rev-list', '--count', 'HEAD'], dest)).toBe('3');
    expectErr(await stack.remote.lsRemote(null, `${daemon.url}/missing.git`), 'NotFound');
  });
});

describe('kill-class cancellation, watchdog and lock policy', () => {
  let slowEnv: IsolatedGitEnv;
  let slow: IntStack;
  let hookDir: string;

  beforeAll(async () => {
    hookDir = mkdtempSync(join(tmpdir(), 'ga-slow-hook-'));
    const hook = join(hookDir, 'slow-pack-objects.sh');
    writeFileSync(hook, '#!/bin/sh\nsleep 3\nexec "$@"\n');
    chmodSync(hook, 0o755);
    // uploadpack.packObjectsHook is honoured only from protected (global) configuration.
    slowEnv = await makeIsolatedGitEnv({ extraConfig: { 'uploadpack.packObjectsHook': hook } });
    slow = await intStack(slowEnv);
  });

  afterAll(async () => {
    await slowEnv.dispose();
    await removeWithRetry(hookDir);
  });

  async function slowRepo(): Promise<{ repo: Repo; other: string }> {
    const repo = await RepoFixture.in(slowEnv)
      .commit('a', { files: files(30, 'one') })
      .remote('origin')
      .build();
    const other = `${repo.path}-other`;
    await repo.git(['clone', '-q', '--no-local', originOf(repo), other], {
      cwd: dirname(repo.path),
    });
    await repo.git(['commit', '-q', '--allow-empty', '-m', 'more'], { cwd: other });
    await repo.git(['push', '-q', 'origin', 'main'], { cwd: other });
    return { repo, other };
  }

  it('a fetch killed mid-transfer leaves a valid repository and the next fetch succeeds', async () => {
    const { repo } = await slowRepo();
    const info = infoOf(repo, 'kill-fetch');
    const before = await gitText(repo, ['for-each-ref']);
    const op = slow.remote.fetch(info, { remotes: ['origin'] }, { stallTimeoutMs: 60_000 });
    setTimeout(() => {
      op.cancel();
    }, 300);
    expectErr(await op.result, 'Cancelled');
    expect(await gitText(repo, ['for-each-ref'])).toBe(before);
    await repo.git(['fsck', '--no-progress']);
    expect(existsSync(join(repo.gitDir, 'index.lock'))).toBe(false);
    const again = unwrap(await slow.remote.fetch(info, { remotes: ['origin'] }).result);
    expect(again.updates.map((u) => u.ref)).toEqual(['refs/remotes/origin/main']);
  }, 30_000);

  it('the watchdog kills a stalled fetch (Timeout, networkStalled) and the repo stays usable', async () => {
    const { repo } = await slowRepo();
    const info = infoOf(repo, 'stall');
    const e = expectErr(
      await slow.remote.fetch(info, { remotes: ['origin'] }, { stallTimeoutMs: 400 }).result,
      'Timeout',
    );
    expect(e.details['reason']).toBe('networkStalled');
    await repo.git(['fsck', '--no-progress']);
    unwrap(await slow.remote.lsRemote(info, 'origin'));
  }, 30_000);

  it('a clone killed mid-transfer removes its destination', async () => {
    const { repo } = await slowRepo();
    const dest = `${repo.path}-killed-clone`;
    const op = slow.remote.clone(fileUrl(originOf(repo)), dest);
    setTimeout(() => {
      op.cancel();
    }, 300);
    expectErr(await op.result, 'Cancelled');
    expect(existsSync(dest)).toBe(false);
  }, 30_000);

  it('removes a ref lock created during a killed fetch, keeps a pre-existing one', async () => {
    const { repo } = await slowRepo();
    const info = infoOf(repo, 'locks');
    const old = join(repo.gitDir, 'refs', 'remotes', 'origin', 'old.lock');
    writeFileSync(old, '');
    const op = slow.remote.fetch(info, { remotes: ['origin'] });
    const fresh = join(repo.gitDir, 'refs', 'remotes', 'origin', 'main.lock');
    setTimeout(() => {
      // Stands in for the ref lock git holds while updating (written after our spawn).
      writeFileSync(fresh, '');
      op.cancel();
    }, 300);
    expectErr(await op.result, 'Cancelled');
    expect(existsSync(fresh)).toBe(false);
    expect(existsSync(old)).toBe(true);
  }, 30_000);
});
