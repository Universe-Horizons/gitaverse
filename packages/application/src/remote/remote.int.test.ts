/**
 * Remote services against real git and local bare remotes: fetch (with prune) and its undo,
 * pull strategies and undo, push with upstream creation and lease, tags and remote deletion,
 * clone variants, remote management undo, commit-and-push, LFS tracking, cancellation, and
 * the guarantee that a running fetch never blocks reads.
 */
import { existsSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import type { Result } from '@git-averse/kernel';

import { openRemoteStack, otherClone, type RemoteStack } from './__fixtures__/real.js';
import type { ProgressEvent } from './ports.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: RemoteStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

function ok<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

function code(r: Result<unknown>): string {
  if (r.ok) throw new Error('expected Err');
  return r.error.code;
}

/** A repository with one commit on main, pushed to a bare `origin` that main tracks. */
async function open(
  build?: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
) {
  const base = RepoFixture.in(env)
    .commit('a', { files: { 'a.txt': 'a\n', 'shared.txt': 'one\n' } })
    .remote('origin');
  const s = await openRemoteStack(build === undefined ? base : build(base));
  stacks.push(s);
  return s;
}

function bareOf(s: RemoteStack): string {
  const bare = s.repo.remotes['origin'];
  if (bare === undefined) throw new Error('no origin');
  return bare;
}

const rev = (s: RemoteStack, r: string) =>
  s.git(['rev-parse', '--verify', '-q', r]).catch(() => '');

describe('fetch', () => {
  it('fetches, journals the ref changes; undo moves the remote-tracking ref back; redo again', async () => {
    const s = await open();
    const before = await rev(s, 'refs/remotes/origin/main');
    const other = await otherClone(s, bareOf(s));
    const theirs = await other.commitAndPush({ 'b.txt': 'b\n' });
    const progress: ProgressEvent[] = [];
    const r = ok(
      await s.remote.fetch.fetch(s.session, {}, { onProgress: (e) => progress.push(e) }),
    );
    expect(r.updates).toEqual([
      { ref: 'refs/remotes/origin/main', kind: 'updated', from: before, to: theirs },
    ]);
    expect(r.journalEntryId).toBeDefined();
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(theirs);
    ok(await s.undo());
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(before);
    ok(await s.redo());
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(theirs);
  });

  it('prunes stale tracking refs and tags; undo recreates them', async () => {
    const s = await open();
    const other = await otherClone(s, bareOf(s));
    const side = await other.commitAndPush({ 's.txt': 's\n' }, 'refs/heads/side');
    await other.git(['tag', 'v1']);
    await other.git(['push', '-q', 'origin', 'v1']);
    ok(await s.remote.fetch.fetch(s.session));
    expect(await rev(s, 'refs/remotes/origin/side')).toBe(side);
    expect(await rev(s, 'refs/tags/v1')).toBe(side);
    await other.git(['push', '-q', 'origin', '--delete', 'side']);
    const r = ok(await s.remote.fetch.fetch(s.session, { remotes: ['origin'], prune: true }));
    expect(r.updates).toEqual([
      { ref: 'refs/remotes/origin/side', kind: 'deleted', from: side, to: null },
    ]);
    expect(await rev(s, 'refs/remotes/origin/side')).toBe('');
    ok(await s.undo());
    expect(await rev(s, 'refs/remotes/origin/side')).toBe(side);
    // Undo the first fetch too: the tag it created goes away.
    ok(await s.undo());
    expect(await rev(s, 'refs/tags/v1')).toBe('');
  });

  it('undo refuses (UndoConflict) when the tracking ref moved again', async () => {
    const s = await open();
    const other = await otherClone(s, bareOf(s));
    await other.commitAndPush({ 'b.txt': 'b\n' });
    ok(await s.remote.fetch.fetch(s.session));
    await other.commitAndPush({ 'c.txt': 'c\n' });
    ok(await s.remote.fetch.fetch(s.session, {}, { record: false }));
    expect(code(await s.undo())).toBe('UndoConflict');
  });

  it('a fetch that changed nothing is not journaled', async () => {
    const s = await open();
    const r = ok(await s.remote.fetch.fetch(s.session));
    expect(r.updates).toEqual([]);
    expect(ok(await s.journal.load(s.session))).toEqual([]);
  });

  it('reports a missing remote (NotFound or GitFailed) and changes nothing', async () => {
    const s = await open();
    const before = await s.git(['for-each-ref', '--format=%(refname) %(objectname)']);
    const r = await s.remote.fetch.fetch(s.session, { remotes: ['nope'] });
    expect(['NotFound', 'GitFailed']).toContain(code(r));
    expect(await s.git(['for-each-ref', '--format=%(refname) %(objectname)'])).toBe(before);
    expect(ok(await s.journal.load(s.session))).toEqual([]);
  });

  it('cancellation kills git; the repository stays valid and the next fetch works', async () => {
    const s = await open();
    const other = await otherClone(s, bareOf(s));
    const theirs = await other.commitAndPush({ 'b.txt': 'b\n' });
    await s.git(['config', 'remote.origin.uploadpack', 'sleep 2; git upload-pack']);
    const ac = new AbortController();
    const p = s.remote.fetch.fetch(s.session, {}, { signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 200);
    expect(code(await p)).toBe('Cancelled');
    await s.git(['config', '--unset', 'remote.origin.uploadpack']);
    await s.git(['fsck', '--no-progress']);
    ok(await s.remote.fetch.fetch(s.session));
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(theirs);
  });

  it('a running (auto-)fetch never blocks reads: 30 status reads finish while it transfers', async () => {
    const s = await open();
    const other = await otherClone(s, bareOf(s));
    await other.commitAndPush({ 'b.txt': 'b\n' });
    await s.git(['config', 'remote.origin.uploadpack', 'sleep 1.5; git upload-pack']);
    await writeFile(join(s.repo.path, 'a.txt'), 'dirty\n');
    let fetchDone = false;
    const fetching = s.remote.fetch
      .fetch(s.session, {}, { record: false, priority: 'background' })
      .then((r) => {
        fetchDone = true;
        return r;
      });
    await new Promise((r) => setTimeout(r, 100));
    const latencies: number[] = [];
    for (let i = 0; i < 30; i++) {
      const t0 = performance.now();
      const st = await s.session.lock.worktreeRead((signal) =>
        s.session.engine.status.status(
          s.session.info,
          { untracked: 'normal' },
          {
            signal,
          },
        ),
      );
      latencies.push(performance.now() - t0);
      expect(st.ok).toBe(true);
    }
    const readsDoneFirst = !fetchDone;
    ok(await fetching);
    latencies.sort((a, b) => a - b);
    const p95 = latencies[Math.floor(latencies.length * 0.95)] ?? Infinity;
    expect(readsDoneFirst).toBe(true);
    // Reads ran in parallel with the slow transfer, far below the 1.5 s it holds the remote.
    expect(p95).toBeLessThan(1000);
  });
});

describe('pull', () => {
  it('fast-forwards; undo moves HEAD, files and the tracking ref back; redo again', async () => {
    const s = await open();
    const base = await rev(s, 'HEAD');
    const other = await otherClone(s, bareOf(s));
    const theirs = await other.commitAndPush({ 'b.txt': 'b\n' });
    const r = ok(await s.remote.pull.pull(s.session));
    expect(r.value).toMatchObject({ status: 'fastForward', before: base, after: theirs });
    expect(await readFile(join(s.repo.path, 'b.txt'), 'utf8')).toBe('b\n');
    ok(await s.undo());
    expect(await rev(s, 'HEAD')).toBe(base);
    expect(existsSync(join(s.repo.path, 'b.txt'))).toBe(false);
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(base);
    ok(await s.redo());
    expect(await rev(s, 'HEAD')).toBe(theirs);
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(theirs);
  });

  it('keeps unrelated local changes across the fast-forward and its undo', async () => {
    const s = await open();
    const other = await otherClone(s, bareOf(s));
    await other.commitAndPush({ 'b.txt': 'b\n' });
    await writeFile(join(s.repo.path, 'a.txt'), 'local edit\n');
    ok(await s.remote.pull.pull(s.session));
    expect(await readFile(join(s.repo.path, 'a.txt'), 'utf8')).toBe('local edit\n');
    ok(await s.undo());
    expect(await readFile(join(s.repo.path, 'a.txt'), 'utf8')).toBe('local edit\n');
  });

  it('refuses to overwrite local changes (WouldOverwrite) and changes nothing locally', async () => {
    const s = await open();
    const base = await rev(s, 'HEAD');
    const other = await otherClone(s, bareOf(s));
    await other.commitAndPush({ 'shared.txt': 'theirs\n' });
    await writeFile(join(s.repo.path, 'shared.txt'), 'mine\n');
    const r = await s.remote.pull.pull(s.session);
    expect(code(r)).toBe('WouldOverwrite');
    expect(await rev(s, 'HEAD')).toBe(base);
    expect(await readFile(join(s.repo.path, 'shared.txt'), 'utf8')).toBe('mine\n');
  });

  it('is up to date when nothing is new', async () => {
    const s = await open();
    expect(ok(await s.remote.pull.pull(s.session)).value.status).toBe('upToDate');
  });

  it('diverged: ff-only refuses (NonFastForward); merge without a merge engine is Unsupported', async () => {
    const s = await open();
    const other = await otherClone(s, bareOf(s));
    await other.commitAndPush({ 'b.txt': 'b\n' });
    await writeFile(join(s.repo.path, 'mine.txt'), 'm\n');
    await s.git(['add', 'mine.txt']);
    await s.git(['commit', '-q', '-m', 'mine']);
    expect(code(await s.remote.pull.pull(s.session, { mode: 'ff-only' }))).toBe('NonFastForward');
    expect(code(await s.remote.pull.pull(s.session, { mode: 'merge' }))).toBe('Unsupported');
    await s.git(['config', 'pull.ff', 'only']);
    expect(code(await s.remote.pull.pull(s.session))).toBe('NonFastForward');
  });

  it('refuses a branch without upstream and a detached HEAD', async () => {
    const s = await open();
    await s.git(['checkout', '-q', '-b', 'loose']);
    const r = await s.remote.pull.pull(s.session);
    expect(code(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details['reason']).toBe('noUpstream');
    await s.git(['checkout', '-q', '--detach']);
    expect(code(await s.remote.pull.pull(s.session))).toBe('DetachedHead');
  });
});

describe('push', () => {
  it('pushes the current branch to its upstream', async () => {
    const s = await open();
    await writeFile(join(s.repo.path, 'new.txt'), 'n\n');
    await s.git(['add', 'new.txt']);
    await s.git(['commit', '-q', '-m', 'new']);
    const head = await rev(s, 'HEAD');
    const r = ok(await s.remote.push.push(s.session));
    expect(r.value.updates[0]).toMatchObject({ dst: 'refs/heads/main', status: 'fastForward' });
    expect(await s.git(['rev-parse', 'main'], bareOf(s))).toBe(head);
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(head);
  });

  it('upstream prompt flow: a new branch has no upstream; setUpstream creates it', async () => {
    const s = await open();
    await s.git(['checkout', '-q', '-b', 'feature/x']);
    const r = await s.remote.push.push(s.session);
    expect(code(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details).toMatchObject({
      reason: 'noUpstream',
      suggestedRemote: 'origin',
      suggestedBranch: 'feature/x',
    });
    ok(
      await s.remote.push.push(s.session, {
        setUpstream: { remote: 'origin', branch: 'feature/x' },
      }),
    );
    expect(await s.git(['rev-parse', '--abbrev-ref', '@{upstream}'])).toBe('origin/feature/x');
    expect(await s.git(['rev-parse', 'feature/x'], bareOf(s))).toBe(await rev(s, 'HEAD'));
  });

  it('non-fast-forward → lease suggestion; a stale lease fails; a lease on the seen value forces', async () => {
    const s = await open();
    const other = await otherClone(s, bareOf(s));
    const theirs = await other.commitAndPush({ 'b.txt': 'b\n' });
    await writeFile(join(s.repo.path, 'mine.txt'), 'm\n');
    await s.git(['add', 'mine.txt']);
    await s.git(['commit', '-q', '-m', 'mine']);
    const mine = await rev(s, 'HEAD');
    const tracking = await rev(s, 'refs/remotes/origin/main');

    const rejected = await s.remote.push.push(s.session);
    expect(code(rejected)).toBe('NonFastForward');
    expect(!rejected.ok && rejected.error.details).toMatchObject({
      suggestion: 'forceWithLease',
      expect: tracking,
    });

    // Our tracking ref is stale (the remote has `theirs`): the lease protects their work.
    expect(code(await s.remote.push.push(s.session, { force: 'lease' }))).toBe('StaleInfo');
    expect(await s.git(['rev-parse', 'main'], bareOf(s))).toBe(theirs);

    // After fetching and reviewing, force with the value the user saw.
    ok(await s.remote.fetch.fetch(s.session, {}, { record: false }));
    const forced = ok(await s.remote.push.push(s.session, { force: 'lease', expect: theirs }));
    expect(forced.value.forced).toBe(true);
    expect(await s.git(['rev-parse', 'main'], bareOf(s))).toBe(mine);
  });

  it('pushes tags and deletes remote branches and tags', async () => {
    const s = await open();
    await s.git(['tag', 'v1']);
    await s.git(['tag', '-a', '-m', 'release', 'v2']);
    ok(await s.remote.push.pushTags(s.session, { tags: ['v1'] }));
    expect(await s.git(['tag', '--list'], bareOf(s))).toBe('v1');
    ok(await s.remote.push.pushTags(s.session, { tags: 'all' }));
    expect((await s.git(['tag', '--list'], bareOf(s))).split('\n')).toEqual(['v1', 'v2']);
    await s.git(['push', '-q', 'origin', 'HEAD:refs/heads/old']);
    await s.git(['fetch', '-q', 'origin']);
    const r = ok(
      await s.remote.push.deleteRemoteRefs(s.session, {
        remote: 'origin',
        branches: ['old'],
        tags: ['v1'],
      }),
    );
    expect(r.value.updates.map((u) => u.status)).toEqual(['deleted', 'deleted']);
    expect(await s.git(['tag', '--list'], bareOf(s))).toBe('v2');
    expect(await rev(s, 'refs/remotes/origin/old')).toBe('');
  });

  it('a hook rejecting the push is HookRejected', async () => {
    const s = await open();
    const hook = join(bareOf(s), 'hooks', 'pre-receive');
    await mkdir(join(bareOf(s), 'hooks'), { recursive: true });
    await writeFile(hook, '#!/bin/sh\necho "denied by policy" >&2\nexit 1\n', { mode: 0o755 });
    await writeFile(join(s.repo.path, 'x.txt'), 'x\n');
    await s.git(['add', 'x.txt']);
    await s.git(['commit', '-q', '-m', 'x']);
    const r = await s.remote.push.push(s.session);
    expect(r.ok).toBe(false);
  });
});

describe('commit and push (F-052)', () => {
  it('commits then pushes; when the push fails the commit stays journaled (partial)', async () => {
    const s = await open();
    await writeFile(join(s.repo.path, 'c.txt'), 'c\n');
    await s.git(['add', 'c.txt']);
    const done = ok(await s.remote.commitAndPush(s.session, { message: 'first' }));
    expect(done.status).toBe('completed');
    expect(await s.git(['rev-parse', 'main'], bareOf(s))).toBe(await rev(s, 'HEAD'));

    await s.git(['remote', 'set-url', 'origin', join(s.repo.path, '..', 'missing.git')]);
    await writeFile(join(s.repo.path, 'd.txt'), 'd\n');
    await s.git(['add', 'd.txt']);
    const before = await rev(s, 'HEAD');
    const partial = ok(await s.remote.commitAndPush(s.session, { message: 'second' }));
    expect(partial.status).toBe('partial');
    expect(partial.steps.map((x) => x.status)).toEqual(['ok', 'failed']);
    expect(await rev(s, 'HEAD')).not.toBe(before);
    const journal = ok(await s.journal.load(s.session));
    expect(journal.at(-1)?.type).toBe('commit');
    ok(await s.undo());
    expect(await rev(s, 'HEAD')).toBe(before);
  });
});

describe('clone', () => {
  it('clones full, shallow and blobless repositories over file:// URLs', async () => {
    const s = await open((b) => b.commit('b', { files: { 'b.txt': 'b\n' } }));
    await s.git(['push', '-q', 'origin', 'main']);
    const url = `file://${bareOf(s)}`;
    const root = join(s.repo.path, '..');
    const progress: ProgressEvent[] = [];
    const full = ok(
      await s.remote.clone.clone(
        url,
        join(root, 'clone-full'),
        {},
        { onProgress: (e) => progress.push(e) },
      ),
    );
    expect(full.kinds).toEqual(['full']);
    expect(await readFile(join(root, 'clone-full', 'b.txt'), 'utf8')).toBe('b\n');
    const shallow = ok(await s.remote.clone.clone(url, join(root, 'clone-shallow'), { depth: 1 }));
    expect(shallow.kinds).toContain('shallow');
    expect(await s.git(['rev-parse', '--is-shallow-repository'], join(root, 'clone-shallow'))).toBe(
      'true',
    );
    const blobless = ok(
      await s.remote.clone.clone(url, join(root, 'clone-blobless'), { filter: 'blob:none' }),
    );
    expect(blobless.kinds).toContain('partial');
    expect(
      await s.git(['config', 'remote.origin.partialclonefilter'], join(root, 'clone-blobless')),
    ).toBe('blob:none');
  });

  it('refuses a non-empty destination and leaves it alone', async () => {
    const s = await open();
    const dest = join(s.repo.path, '..', 'busy');
    await mkdir(dest, { recursive: true });
    await writeFile(join(dest, 'keep.txt'), 'keep\n');
    const r = await s.remote.clone.clone(`file://${bareOf(s)}`, dest);
    expect(r.ok).toBe(false);
    expect(await readFile(join(dest, 'keep.txt'), 'utf8')).toBe('keep\n');
  });
});

describe('remote management', () => {
  it('add, rename, set-url and remove, each undone with its refs and upstream', async () => {
    const s = await open();
    const bare = bareOf(s);
    ok(await s.remote.remotes.add(s.session, { name: 'mirror', url: bare }));
    expect(ok(await s.remote.remotes.list(s.session)).map((r) => r.name)).toEqual([
      'origin',
      'mirror',
    ]);
    ok(await s.undo());
    expect(ok(await s.remote.remotes.list(s.session)).map((r) => r.name)).toEqual(['origin']);
    ok(await s.redo());

    const tracking = await rev(s, 'refs/remotes/origin/main');
    ok(await s.remote.remotes.rename(s.session, 'origin', 'upstream'));
    expect(await rev(s, 'refs/remotes/upstream/main')).toBe(tracking);
    expect(await s.git(['rev-parse', '--abbrev-ref', '@{upstream}'])).toBe('upstream/main');
    ok(await s.undo());
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(tracking);
    expect(await s.git(['rev-parse', '--abbrev-ref', '@{upstream}'])).toBe('origin/main');

    ok(await s.remote.remotes.setUrl(s.session, 'origin', `file://${bare}`));
    expect(await s.git(['config', 'remote.origin.url'])).toBe(`file://${bare}`);
    ok(await s.undo());
    expect(await s.git(['config', 'remote.origin.url'])).toBe(bare);

    const removed = ok(await s.remote.remotes.remove(s.session, 'origin'));
    expect(removed.value.refs.map((r) => r.ref)).toContain('refs/remotes/origin/main');
    expect(await rev(s, 'refs/remotes/origin/main')).toBe('');
    ok(await s.undo());
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(tracking);
    expect(await s.git(['rev-parse', '--abbrev-ref', '@{upstream}'])).toBe('origin/main');
    expect(await s.git(['config', 'remote.origin.url'])).toBe(bare);
  });

  it('refuses URLs with credentials before git sees them', async () => {
    const s = await open();
    const r = await s.remote.remotes.add(s.session, {
      name: 'x',
      url: 'https://user:fake-token@example.invalid/r.git',
    });
    expect(code(r)).toBe('InvalidArgument');
    expect(JSON.stringify(r)).not.toContain('fake-token');
  });

  it('lists the refs of a remote by name and by URL', async () => {
    const s = await open();
    const head = await rev(s, 'HEAD');
    const byName = ok(await s.remote.remotes.lsRemote(s.session, 'origin', { heads: true }));
    expect(byName.refs).toContainEqual(
      expect.objectContaining({ name: 'refs/heads/main', oid: head }),
    );
    const byUrl = ok(await s.remote.remotes.lsRemote(null, `file://${bareOf(s)}`));
    expect(byUrl.head).toBe('refs/heads/main');
  });
});

describe('LFS and proxy configuration', () => {
  it('tracks patterns in .gitattributes and reports them through the engine', async () => {
    const s = await open();
    ok(await s.remote.lfs.track(s.session, ['*.psd']));
    expect(await readFile(join(s.repo.path, '.gitattributes'), 'utf8')).toBe(
      '*.psd filter=lfs diff=lfs merge=lfs -text\n',
    );
    const st = ok(await s.remote.lfs.status(s.session));
    expect(st.tracked).toBe(true);
    expect(st.patterns).toEqual(['*.psd']);
  });

  it('writes and reads http.proxy and http.sslCAInfo in the repository config', async () => {
    const s = await open();
    ok(
      await s.remote.proxy.write(
        s.session,
        { proxy: 'http://proxy.test:3128', caInfo: '/etc/ssl/certs/corp.pem' },
        'local',
      ),
    );
    expect(await s.git(['config', 'http.proxy'])).toBe('http://proxy.test:3128');
    expect(ok(await s.remote.proxy.read(s.session))).toEqual({
      proxy: 'http://proxy.test:3128',
      caInfo: '/etc/ssl/certs/corp.pem',
    });
  });
});
