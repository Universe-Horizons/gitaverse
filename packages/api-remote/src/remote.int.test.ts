/**
 * End-to-end through the API, over both transports, against real git and local bare remotes:
 * clone, fetch, pull, push (upstream flow, rejection and lease), tags and remote deletion,
 * remote management and undo, commit-and-push, LFS, proxy, auto-fetch, cancellation, progress
 * events and the redaction guarantees.
 */
import { existsSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { eventually } from '@git-averse/testing';

import {
  bootRemote,
  codeOf,
  must,
  transportKinds,
  type RemoteRig,
  type TransportKind,
} from './__fixtures__/rig.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const rigs: RemoteRig[] = [];
afterEach(async () => {
  for (const r of rigs.splice(0)) await r.dispose();
});

async function open(kind: TransportKind = 'in-process'): Promise<RemoteRig> {
  const rig = await bootRemote(
    RepoFixture.in(env)
      .commit('a', { files: { 'a.txt': 'a\n', 'shared.txt': 'one\n' } })
      .remote('origin'),
    kind,
  );
  rigs.push(rig);
  return rig;
}

/** A `file://` URL of a local path (also correct for Windows drive paths). */
const fileUrl = (path: string): string => pathToFileURL(path).href;

const rev = (r: RemoteRig, ref: string, cwd?: string) =>
  r.git(['rev-parse', '--verify', '-q', ref], cwd).catch(() => '');

/** Commits `files` in `dir` and pushes `HEAD` to `branch` of origin; returns the new commit. */
async function commitAndPushIn(
  r: RemoteRig,
  dir: string,
  files: Record<string, string>,
  branch = 'main',
): Promise<string> {
  for (const [p, c] of Object.entries(files)) {
    await mkdir(join(dir, p, '..'), { recursive: true });
    await writeFile(join(dir, p), c);
    await r.git(['add', '--', p], dir);
  }
  await r.git(['commit', '-q', '-m', 'other'], dir);
  await r.git(['push', '-q', 'origin', `HEAD:${branch}`], dir);
  return r.git(['rev-parse', 'HEAD'], dir);
}

describe.each(Object.keys(transportKinds) as TransportKind[])('remote flows over %s', (kind) => {
  it('clone -> fetch -> pull -> push against a local bare remote', async () => {
    const r = await open(kind);
    const root = join(r.stack.repo.path, '..');
    const dest = join(root, `other-${kind}`);

    // clone through the API (the "other developer")
    const cloned = must(
      await r.client.call(
        'clone.run',
        { url: fileUrl(r.bare()), dest },
        { correlationId: 'clone-op' },
      ),
    );
    expect(cloned.kinds).toEqual(['full']);
    expect(existsSync(join(dest, '.git'))).toBe(true);
    expect(await readFile(join(dest, 'a.txt'), 'utf8')).toBe('a\n');

    // the other developer pushes; we fetch
    const before = await rev(r, 'refs/remotes/origin/main');
    const theirs = await commitAndPushIn(r, dest, { 'b.txt': 'b\n' });
    const fetched = must(await r.client.call('fetch.run', { repoId: r.repoId }));
    expect(fetched.value.updates).toEqual([
      { ref: 'refs/remotes/origin/main', kind: 'updated', from: before, to: theirs },
    ]);
    expect(fetched.journalEntryId).toBeDefined();
    expect(fetched.warnings).toEqual([]);

    // pull fast-forwards
    const pulled = must(await r.client.call('pull.run', { repoId: r.repoId }));
    expect(pulled.value).toMatchObject({
      status: 'fastForward',
      strategy: 'merge',
      after: theirs,
    });
    expect(await rev(r, 'HEAD')).toBe(theirs);
    expect(await readFile(join(r.stack.repo.path, 'b.txt'), 'utf8')).toBe('b\n');

    // we commit and push
    await writeFile(join(r.stack.repo.path, 'mine.txt'), 'mine\n');
    await r.git(['add', 'mine.txt']);
    await r.git(['commit', '-q', '-m', 'mine']);
    const head = await rev(r, 'HEAD');
    const pushed = must(await r.client.call('push.run', { repoId: r.repoId }));
    expect(pushed.value.updates[0]).toMatchObject({
      dst: 'refs/heads/main',
      status: 'fastForward',
    });
    expect(await r.git(['rev-parse', 'main'], r.bare())).toBe(head);
  });

  it('fetch is undoable through the pipeline and journaled once', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `u-${kind}`);
    must(await r.client.call('clone.run', { url: fileUrl(r.bare()), dest }));
    const before = await rev(r, 'refs/remotes/origin/main');
    const theirs = await commitAndPushIn(r, dest, { 'u.txt': 'u\n' });
    const f = must(await r.client.call('fetch.run', { repoId: r.repoId }));
    expect(await rev(r, 'refs/remotes/origin/main')).toBe(theirs);
    must(await r.stack.undo());
    expect(await rev(r, 'refs/remotes/origin/main')).toBe(before);
    expect(f.journalEntryId).toBeDefined();
    // `record: false` leaves no journal entry.
    const again = must(await r.client.call('fetch.run', { repoId: r.repoId, record: false }));
    expect(again.journalEntryId).toBeUndefined();
    expect(again.value.updates).toHaveLength(1);
  });

  it('fetch with nothing new answers an empty outcome and journals nothing', async () => {
    const r = await open(kind);
    const f = must(await r.client.call('fetch.run', { repoId: r.repoId, remotes: ['origin'] }));
    expect(f.value).toEqual({ remotes: ['origin'], updates: [] });
    expect(f.journalEntryId).toBeUndefined();
  });

  it('fetch of an unknown remote is NotFound/InvalidArgument and changes nothing', async () => {
    const r = await open(kind);
    const res = await r.client.call('fetch.run', { repoId: r.repoId, remotes: ['nope'] });
    expect(['NotFound', 'InvalidArgument']).toContain(codeOf(res));
  });

  it('clone emits network.progress events to the connection', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `p-${kind}`);
    must(
      await r.client.call(
        'clone.run',
        { url: fileUrl(r.bare()), dest },
        { correlationId: 'clone-progress' },
      ),
    );
    await eventually(() => r.events.some((e) => e.name === 'network.progress'), {
      timeoutMs: 3000,
    });
    for (const e of r.events.filter((x) => x.name === 'network.progress')) {
      expect(e.payload).toMatchObject({ opId: 'clone-progress', operation: 'clone' });
    }
  });

  it('upstream prompt flow: no upstream -> details -> preview -> push with setUpstream', async () => {
    const r = await open(kind);
    await r.git(['checkout', '-q', '-b', 'feature/x']);
    const first = await r.client.call('push.run', { repoId: r.repoId });
    expect(first).toMatchObject({
      ok: false,
      error: {
        code: 'PreconditionFailed',
        details: { reason: 'noUpstream', suggestedRemote: 'origin', suggestedBranch: 'feature/x' },
      },
    });
    const plan = must(
      await r.client.call('push.preview', {
        repoId: r.repoId,
        setUpstream: { remote: 'origin', branch: 'feature/x' },
      }),
    );
    expect(plan).toMatchObject({
      remote: 'origin',
      remoteBranch: 'refs/heads/feature/x',
      setUpstream: true,
    });
    expect(await rev(r, 'refs/heads/feature/x', r.bare())).toBe('');
    const pushed = must(
      await r.client.call('push.run', {
        repoId: r.repoId,
        setUpstream: { remote: 'origin', branch: 'feature/x' },
      }),
    );
    expect(pushed.value).toMatchObject({ upstreamSet: true, remoteBranch: 'refs/heads/feature/x' });
    expect(await r.git(['config', 'branch.feature/x.remote'])).toBe('origin');
    expect(await rev(r, 'refs/heads/feature/x', r.bare())).toBe(await rev(r, 'HEAD'));
  });

  it('non-fast-forward rejection suggests a lease; the lease push then succeeds', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `n-${kind}`);
    must(await r.client.call('clone.run', { url: fileUrl(r.bare()), dest }));
    const theirs = await commitAndPushIn(r, dest, { 't.txt': 't\n' });
    await writeFile(join(r.stack.repo.path, 'm.txt'), 'm\n');
    await r.git(['add', 'm.txt']);
    await r.git(['commit', '-q', '-m', 'diverge']);
    const rejected = await r.client.call('push.run', { repoId: r.repoId });
    expect(codeOf(rejected)).toBe('NonFastForward');
    expect(rejected).toMatchObject({ error: { details: { suggestion: 'forceWithLease' } } });
    // A stale lease (we have not fetched) is refused: the remote moved under us.
    const stale = await r.client.call('push.run', {
      repoId: r.repoId,
      force: 'lease',
      expect: await rev(r, 'refs/remotes/origin/main'),
    });
    expect(codeOf(stale)).toBe('StaleInfo');
    must(await r.client.call('fetch.run', { repoId: r.repoId }));
    const forced = must(
      await r.client.call('push.run', { repoId: r.repoId, force: 'lease', expect: theirs }),
    );
    expect(forced.value).toMatchObject({ forced: true });
    expect(await r.git(['rev-parse', 'main'], r.bare())).toBe(await rev(r, 'HEAD'));
  });

  it('pull of diverged histories without a merge port is Unsupported; ff-only is NonFastForward', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `d-${kind}`);
    must(await r.client.call('clone.run', { url: fileUrl(r.bare()), dest }));
    await commitAndPushIn(r, dest, { 'x.txt': 'x\n' });
    await writeFile(join(r.stack.repo.path, 'y.txt'), 'y\n');
    await r.git(['add', 'y.txt']);
    await r.git(['commit', '-q', '-m', 'y']);
    expect(codeOf(await r.client.call('pull.run', { repoId: r.repoId, mode: 'ff-only' }))).toBe(
      'NonFastForward',
    );
    expect(codeOf(await r.client.call('pull.run', { repoId: r.repoId, mode: 'merge' }))).toBe(
      'Unsupported',
    );
  });

  it('pull on a branch without upstream is PreconditionFailed', async () => {
    const r = await open(kind);
    await r.git(['checkout', '-q', '-b', 'loose']);
    expect(await r.client.call('pull.run', { repoId: r.repoId })).toMatchObject({
      ok: false,
      error: { code: 'PreconditionFailed', details: { reason: 'noUpstream' } },
    });
  });

  it('pushes and deletes tags and branches on the remote', async () => {
    const r = await open(kind);
    await r.git(['tag', 'v1']);
    await r.git(['tag', '-a', 'v2', '-m', 'two']);
    const all = must(await r.client.call('push.tags', { repoId: r.repoId, tags: 'all' }));
    expect(all.value.updates.map((u) => u.dst).sort()).toEqual(['refs/tags/v1', 'refs/tags/v2']);
    expect(await rev(r, 'refs/tags/v1', r.bare())).not.toBe('');
    await r.git(['push', '-q', 'origin', 'main:refs/heads/old']);
    const del = must(
      await r.client.call('push.deleteRefs', {
        repoId: r.repoId,
        remote: 'origin',
        branches: ['old'],
        tags: ['v1'],
      }),
    );
    expect(del.value.updates.map((u) => [u.dst, u.status]).sort()).toEqual([
      ['refs/heads/old', 'deleted'],
      ['refs/tags/v1', 'deleted'],
    ]);
    expect(await rev(r, 'refs/heads/old', r.bare())).toBe('');
    expect(await rev(r, 'refs/tags/v1', r.bare())).toBe('');
    expect(await rev(r, 'refs/tags/v2', r.bare())).not.toBe('');
    // Single tag by short name.
    await r.git(['tag', 'v3']);
    const one = must(
      await r.client.call('push.tags', { repoId: r.repoId, remote: 'origin', tags: ['v3'] }),
    );
    expect(one.value.updates.map((u) => u.dst)).toEqual(['refs/tags/v3']);
  });

  it('remote management: add, rename, setUrl, remove, each undoable', async () => {
    const r = await open(kind);
    const other = join(r.stack.repo.path, '..', `second-${kind}.git`);
    await r.git(['init', '-q', '--bare', other]);
    const added = must(
      await r.client.call('remote.add', {
        repoId: r.repoId,
        name: 'second',
        url: fileUrl(other),
      }),
    );
    expect(added.value).toMatchObject({ name: 'second', fetchUrl: fileUrl(other) });
    expect(added.journalEntryId).toBeDefined();
    const listed = must(await r.client.call('remote.list', { repoId: r.repoId }));
    expect(listed.remotes.map((x) => x.name)).toEqual(['origin', 'second']);

    const renamed = must(
      await r.client.call('remote.rename', { repoId: r.repoId, from: 'second', to: 'backup' }),
    );
    expect(renamed.value.name).toBe('backup');
    const set = must(
      await r.client.call('remote.setUrl', {
        repoId: r.repoId,
        name: 'backup',
        url: `${fileUrl(other)}/`,
      }),
    );
    expect(set.value.previous).toBe(fileUrl(other));
    const removed = must(
      await r.client.call('remote.remove', { repoId: r.repoId, name: 'backup' }),
    );
    expect(removed.value.url).toBe(`${fileUrl(other)}/`);
    expect(
      must(await r.client.call('remote.list', { repoId: r.repoId })).remotes.map((x) => x.name),
    ).toEqual(['origin']);

    must(await r.stack.undo());
    expect(
      must(await r.client.call('remote.list', { repoId: r.repoId })).remotes.map((x) => x.name),
    ).toEqual(['origin', 'backup']);
    must(await r.stack.undo());
    must(await r.stack.undo());
    must(await r.stack.undo());
    expect(
      must(await r.client.call('remote.list', { repoId: r.repoId })).remotes.map((x) => x.name),
    ).toEqual(['origin']);
  });

  it('remote management errors: duplicate name, unknown remote, bad name, URL with credentials', async () => {
    const r = await open(kind);
    expect(
      codeOf(
        await r.client.call('remote.add', { repoId: r.repoId, name: 'origin', url: 'file:///x' }),
      ),
    ).toBe('PreconditionFailed');
    expect(codeOf(await r.client.call('remote.remove', { repoId: r.repoId, name: 'ghost' }))).toBe(
      'NotFound',
    );
    expect(
      codeOf(
        await r.client.call('remote.add', { repoId: r.repoId, name: 'bad name', url: 'file:///x' }),
      ),
    ).toBe('InvalidArgument');
    expect(
      codeOf(
        await r.client.call('remote.add', {
          repoId: r.repoId,
          name: 'cred',
          url: 'https://me:pw@h.test/r.git',
        }),
      ),
    ).toBe('InvalidArgument');
    expect(must(await r.client.call('remote.list', { repoId: r.repoId })).remotes).toHaveLength(1);
  });

  it('remote.refs lists the refs of a remote by name and of a bare repository by path', async () => {
    const r = await open(kind);
    await r.git(['tag', '-a', 'v9', '-m', 'nine']);
    await r.git(['push', '-q', 'origin', 'main', 'v9']);
    const byName = must(await r.client.call('remote.refs', { repoId: r.repoId, remote: 'origin' }));
    expect(byName.refs.map((x) => x.name)).toEqual(
      expect.arrayContaining(['refs/heads/main', 'refs/tags/v9']),
    );
    expect(byName.head).toBe('refs/heads/main');
    const tag = byName.refs.find((x) => x.name === 'refs/tags/v9');
    expect(tag?.peeled).toBe(await rev(r, 'HEAD'));
    const byPath = must(await r.client.call('remote.refs', { remote: r.bare(), heads: true }));
    expect(byPath.refs.every((x) => x.name.startsWith('refs/heads/'))).toBe(true);
    expect(codeOf(await r.client.call('remote.refs', { remote: 'origin' }))).toBe(
      'InvalidArgument',
    );
  });

  it('commit-and-push: completed, then partial when the push fails (the commit stays, undoable)', async () => {
    const r = await open(kind);
    await writeFile(join(r.stack.repo.path, 'c.txt'), 'c\n');
    await r.git(['add', 'c.txt']);
    const done = must(
      await r.client.call('push.commitAndPush', { repoId: r.repoId, commit: { message: 'first' } }),
    );
    expect(done.status).toBe('completed');
    expect(await r.git(['rev-parse', 'main'], r.bare())).toBe(await rev(r, 'HEAD'));

    await r.git(['remote', 'set-url', 'origin', join(r.stack.repo.path, '..', 'missing.git')]);
    await writeFile(join(r.stack.repo.path, 'd.txt'), 'd\n');
    await r.git(['add', 'd.txt']);
    const before = await rev(r, 'HEAD');
    const partial = must(
      await r.client.call('push.commitAndPush', {
        repoId: r.repoId,
        commit: { message: 'second' },
      }),
    );
    expect(partial.status).toBe('partial');
    expect(partial.steps.map((s) => s.status)).toEqual(['ok', 'failed']);
    expect(await rev(r, 'HEAD')).not.toBe(before);
    must(await r.stack.undo());
    expect(await rev(r, 'HEAD')).toBe(before);
  });

  it('commit-and-push with nothing staged fails on the commit and pushes nothing', async () => {
    const r = await open(kind);
    const headBefore = await r.git(['rev-parse', 'main'], r.bare());
    const res = await r.client.call('push.commitAndPush', {
      repoId: r.repoId,
      commit: { message: 'empty' },
    });
    expect(res.ok).toBe(false);
    expect(await r.git(['rev-parse', 'main'], r.bare())).toBe(headBefore);
  });

  it('LFS: status, track and untrack patterns in .gitattributes', async () => {
    const r = await open(kind);
    const s0 = must(await r.client.call('lfs.status', { repoId: r.repoId }));
    expect(s0.tracked).toBe(false);
    const t = must(
      await r.client.call('lfs.track', {
        repoId: r.repoId,
        patterns: ['*.psd', 'assets/**/*.bin'],
      }),
    );
    expect(t.added).toEqual(['*.psd', 'assets/**/*.bin']);
    const text = await readFile(join(r.stack.repo.path, '.gitattributes'), 'utf8');
    expect(text).toContain('*.psd filter=lfs diff=lfs merge=lfs -text');
    expect(
      must(await r.client.call('lfs.track', { repoId: r.repoId, patterns: ['*.psd'] })).added,
    ).toEqual([]);
    expect(must(await r.client.call('lfs.status', { repoId: r.repoId })).patterns).toEqual([
      '*.psd',
      'assets/**/*.bin',
    ]);
    const u = must(await r.client.call('lfs.untrack', { repoId: r.repoId, patterns: ['*.psd'] }));
    expect(u.removed).toEqual(['*.psd']);
    expect(await readFile(join(r.stack.repo.path, '.gitattributes'), 'utf8')).not.toContain(
      '*.psd',
    );
  });

  it('proxy: per-command settings validate; git config round-trips; credentials in the URL are refused', async () => {
    const r = await open(kind);
    must(
      await r.client.call('proxy.set', {
        settings: { url: 'http://127.0.0.1:3128', noProxy: 'localhost,127.0.0.1' },
      }),
    );
    expect(must(await r.client.call('proxy.get', {})).settings).toEqual({
      url: 'http://127.0.0.1:3128',
      noProxy: 'localhost,127.0.0.1',
    });
    expect(
      codeOf(await r.client.call('proxy.set', { settings: { url: 'http://u:p@127.0.0.1:3128' } })),
    ).toBe('InvalidArgument');
    expect(codeOf(await r.client.call('proxy.set', { settings: { url: 'ftp-ish' } }))).toBe(
      'InvalidArgument',
    );
    // A rejected change leaves the previous settings.
    expect(must(await r.client.call('proxy.get', {})).settings?.url).toBe('http://127.0.0.1:3128');
    must(await r.client.call('proxy.set', { settings: null }));
    expect(must(await r.client.call('proxy.get', {})).settings).toBeNull();

    must(
      await r.client.call('proxy.writeConfig', {
        repoId: r.repoId,
        proxy: 'http://127.0.0.1:8080',
        scope: 'local',
      }),
    );
    expect(await r.git(['config', '--local', 'http.proxy'])).toBe('http://127.0.0.1:8080');
    expect(must(await r.client.call('proxy.readConfig', { repoId: r.repoId })).proxy).toBe(
      'http://127.0.0.1:8080',
    );
    must(
      await r.client.call('proxy.writeConfig', { repoId: r.repoId, proxy: null, scope: 'local' }),
    );
    expect(must(await r.client.call('proxy.readConfig', { repoId: r.repoId })).proxy).toBeNull();
  });

  it('auto-fetch: configure immediate emits started/finished events; interval 0 stops it', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `af-${kind}`);
    must(await r.client.call('clone.run', { url: fileUrl(r.bare()), dest }));
    const theirs = await commitAndPushIn(r, dest, { 'af.txt': 'af\n' });
    must(
      await r.client.call('autoFetch.configure', {
        repoId: r.repoId,
        intervalMin: 30,
        immediate: true,
      }),
    );
    await eventually(() => r.events.some((e) => e.name === 'autoFetch.finished'), {
      timeoutMs: 15_000,
    });
    expect(r.events.map((e) => e.name)).toEqual(
      expect.arrayContaining(['autoFetch.started', 'autoFetch.finished']),
    );
    expect(r.events.find((e) => e.name === 'autoFetch.finished')?.payload).toMatchObject({
      repoId: r.repoId,
      updates: 1,
    });
    expect(await rev(r, 'refs/remotes/origin/main')).toBe(theirs);
    expect(must(await r.client.call('autoFetch.status', { repoId: r.repoId }))).toMatchObject({
      configured: true,
      intervalMin: 30,
    });
    // Auto-fetch is not journaled.
    expect(must(await r.stack.journal.load(r.stack.session))).toEqual([]);
    must(await r.client.call('autoFetch.configure', { repoId: r.repoId, intervalMin: 0 }));
    expect(must(await r.client.call('autoFetch.status', { repoId: r.repoId })).configured).toBe(
      false,
    );
  });

  it('cancelling a running fetch kills git; the repository stays valid and the next fetch works', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `c-${kind}`);
    must(await r.client.call('clone.run', { url: fileUrl(r.bare()), dest }));
    const theirs = await commitAndPushIn(r, dest, { 'c.txt': 'c\n' });
    await r.git(['config', 'remote.origin.uploadpack', 'sleep 2; git upload-pack']);
    const pending = r.client.call('fetch.run', { repoId: r.repoId }, { requestId: 'fetch-cancel' });
    setTimeout(() => {
      r.client.cancel('fetch-cancel');
    }, 250);
    expect(codeOf(await pending)).toBe('Cancelled');
    await r.git(['config', '--unset', 'remote.origin.uploadpack']);
    await r.git(['fsck', '--no-progress']);
    must(await r.client.call('fetch.run', { repoId: r.repoId }));
    expect(await rev(r, 'refs/remotes/origin/main')).toBe(theirs);
  });

  it('a clone into a non-empty directory is refused and the directory is untouched', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `busy-${kind}`);
    await mkdir(dest, { recursive: true });
    await writeFile(join(dest, 'keep.txt'), 'keep\n');
    const res = await r.client.call('clone.run', { url: fileUrl(r.bare()), dest });
    expect(res.ok).toBe(false);
    expect(await readFile(join(dest, 'keep.txt'), 'utf8')).toBe('keep\n');
  });

  it('a clone of a missing repository fails without leaving a directory behind', async () => {
    const r = await open(kind);
    const dest = join(r.stack.repo.path, '..', `ghost-${kind}`);
    const res = await r.client.call('clone.run', {
      url: fileUrl(join(dest, '..', 'nowhere.git')),
      dest,
    });
    expect(res.ok).toBe(false);
    expect(existsSync(dest)).toBe(false);
  });

  it('clone variants: shallow, partial, bare, single branch, sparse', async () => {
    const r = await open(kind);
    await r.git(['push', '-q', 'origin', 'main']);
    const url = fileUrl(r.bare());
    const root = join(r.stack.repo.path, '..');
    const shallow = must(
      await r.client.call('clone.run', { url, dest: join(root, `sh-${kind}`), depth: 1 }),
    );
    expect(shallow.kinds).toContain('shallow');
    const partial = must(
      await r.client.call('clone.run', {
        url,
        dest: join(root, `pa-${kind}`),
        filter: 'blob:none',
      }),
    );
    expect(partial.kinds).toContain('partial');
    const bare = must(
      await r.client.call('clone.run', { url, dest: join(root, `ba-${kind}.git`), bare: true }),
    );
    expect(bare.kinds).toContain('bare');
    expect(await r.git(['rev-parse', '--is-bare-repository'], join(root, `ba-${kind}.git`))).toBe(
      'true',
    );
    must(
      await r.client.call('clone.run', {
        url,
        dest: join(root, `si-${kind}`),
        singleBranch: true,
        branch: 'main',
        origin: 'up',
      }),
    );
    expect(await r.git(['remote'], join(root, `si-${kind}`))).toBe('up');
    expect(
      codeOf(
        await r.client.call('clone.run', {
          url,
          dest: join(root, `bs-${kind}`),
          bare: true,
          sparsePaths: ['a'],
        }),
      ),
    ).toBe('InvalidArgument');
  });
});
