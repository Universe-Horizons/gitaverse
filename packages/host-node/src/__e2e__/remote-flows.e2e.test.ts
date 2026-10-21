/**
 * End-to-end (Round 2, 0.3): the remote features through `createCore` as the UI drives them,
 * over both transports, against real git and local bare remotes (and a smart-HTTP server on
 * 127.0.0.1 for credentials). Nothing touches the network or the user's credential helpers.
 *
 * Flows: add remote -> fetch -> pull (fast-forward, merge, rebase, ff-only refusal) -> push;
 * force-with-lease (stale refusal, then success); clone of a local bare repository; auth failure
 * surfaced as `AuthFailed`; credentials kept in the isolated store only; cancellation mid-fetch.
 */
import { existsSync } from 'node:fs';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import { basename, dirname, join } from 'node:path';
import { pathToFileURL } from 'node:url';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import {
  bootFeatureCore,
  codeOf,
  ok,
  transportKinds,
  type FeatureCore,
  type TransportKind,
} from '../__fixtures__/features.js';
import { startHttpGitServer } from '../__fixtures__/http-git-server.js';
import type { HostEvents } from '../methods.js';

let iso: IsolatedGitEnv;
const cleanup: (() => Promise<void>)[] = [];

beforeAll(async () => {
  iso = await makeIsolatedGitEnv();
});
afterEach(async () => {
  for (const fn of cleanup.splice(0).reverse()) await fn();
});
afterAll(async () => {
  await iso.dispose();
});

const dec = new TextDecoder();
const fileUrl = (p: string): string => pathToFileURL(p).href;

interface Setup {
  readonly f: FeatureCore;
  readonly repo: Repo;
  readonly repoId: string;
  readonly bare: string;
  git(args: readonly string[], cwd?: string): Promise<string>;
}

async function setup(
  kind: TransportKind,
  events: readonly (keyof HostEvents)[] = [],
): Promise<Setup> {
  const repo = await RepoFixture.in(iso)
    .commit('a', { files: { 'a.txt': 'a\n', 'shared.txt': 'one\n' } })
    .remote('origin')
    .build();
  cleanup.push(() => repo.dispose());
  const f = await bootFeatureCore(iso, kind, { events });
  cleanup.push(() => f.dispose());
  const bare = repo.remotes['origin'];
  if (bare === undefined) throw new Error('no origin');
  const git = async (args: readonly string[], cwd?: string): Promise<string> =>
    dec.decode((await repo.git(args, cwd === undefined ? {} : { cwd })).stdout).trim();
  // The fixture's main has no upstream yet.
  await git(['push', '-q', '-u', 'origin', 'main']);
  return { f, repo, repoId: await f.open(repo.path), bare, git };
}

const rev = (s: Setup, ref: string, cwd?: string): Promise<string> =>
  s.git(['rev-parse', '--verify', '-q', ref], cwd).catch(() => '');

/** Commits `files` in `dir` and pushes HEAD to `branch` of its origin. */
async function commitAndPushIn(
  s: Setup,
  dir: string,
  files: Record<string, string>,
  branch = 'main',
): Promise<string> {
  for (const [p, c] of Object.entries(files)) {
    await writeFile(join(dir, p), c);
    await s.git(['add', '--', p], dir);
  }
  await s.git(['commit', '-q', '-m', `other ${Object.keys(files).join(',')}`], dir);
  await s.git(['push', '-q', 'origin', `HEAD:${branch}`], dir);
  return s.git(['rev-parse', 'HEAD'], dir);
}

async function commitHere(s: Setup, file: string, content: string): Promise<string> {
  await writeFile(join(s.repo.path, file), content);
  await s.git(['add', '--', file]);
  await s.git(['commit', '-q', '-m', `mine ${file}`]);
  return rev(s, 'HEAD');
}

/** Clones origin through the API into a sibling directory (the "other developer"). */
async function cloneOther(s: Setup, name: string): Promise<string> {
  const dest = join(dirname(s.repo.path), `${basename(s.repo.path)}-${name}`);
  const cloned = ok(await s.f.client.call('clone.run', { url: fileUrl(s.bare), dest }));
  expect(cloned.kinds).toEqual(['full']);
  return dest;
}

describe.each(transportKinds)('remote flows through createCore over %s', (kind) => {
  it('add remote -> fetch -> pull (ff, merge, rebase, ff-only) -> push; the local steps are journaled and undoable', async () => {
    const s = await setup(kind, ['network.progress']);
    const { client } = s.f;

    // add a second remote and push to it with upstream creation
    const backup = join(dirname(s.repo.path), `${basename(s.repo.path)}-backup.git`);
    await s.git(['init', '-q', '--bare', backup]);
    const added = ok(
      await client.call('remote.add', { repoId: s.repoId, name: 'backup', url: fileUrl(backup) }),
    );
    expect(added.value.name).toBe('backup');
    expect(added.journalEntryId).toBeDefined();
    const listed = ok(await client.call('remote.list', { repoId: s.repoId }));
    expect(listed.remotes.map((r) => r.name).sort()).toEqual(['backup', 'origin']);
    await s.git(['checkout', '-q', '-b', 'side']);
    const pushedSide = ok(
      await client.call('push.run', {
        repoId: s.repoId,
        setUpstream: { remote: 'backup', branch: 'side' },
      }),
    );
    expect(pushedSide.value).toMatchObject({ upstreamSet: true });
    expect(await rev(s, 'refs/heads/side', backup)).toBe(await rev(s, 'HEAD'));
    await s.git(['checkout', '-q', 'main']);

    // fetch what another developer pushed, then fast-forward
    const other = await cloneOther(s, `ff-${kind}`);
    const before = await rev(s, 'refs/remotes/origin/main');
    const theirs1 = await commitAndPushIn(s, other, { 'b.txt': 'b\n' });
    const fetched = ok(await client.call('fetch.run', { repoId: s.repoId }));
    expect(fetched.value.updates).toContainEqual({
      ref: 'refs/remotes/origin/main',
      kind: 'updated',
      from: before,
      to: theirs1,
    });
    expect(fetched.journalEntryId).toBeDefined();
    const ff = ok(await client.call('pull.run', { repoId: s.repoId }));
    expect(ff.value).toMatchObject({ status: 'fastForward', after: theirs1 });

    // diverged: ff-only is refused and changes nothing
    const theirs2 = await commitAndPushIn(s, other, { 'c.txt': 'c\n' });
    const mine1 = await commitHere(s, 'm1.txt', 'm1\n');
    expect(codeOf(await client.call('pull.run', { repoId: s.repoId, mode: 'ff-only' }))).toBe(
      'NonFastForward',
    );
    expect(await rev(s, 'HEAD')).toBe(mine1);

    // diverged: merge (the M-29 merge port serves pull in the core)
    const merged = ok(await client.call('pull.run', { repoId: s.repoId, mode: 'merge' }));
    expect(merged.value).toMatchObject({ strategy: 'merge', status: 'merged', before: mine1 });
    const parents = (await s.git(['rev-list', '--parents', '-n1', 'HEAD'])).split(' ');
    expect(parents.slice(1).sort()).toEqual([mine1, theirs2].sort());
    expect(await readFile(join(s.repo.path, 'c.txt'), 'utf8')).toBe('c\n');

    // diverged again: rebase replays our commits on top of theirs (git drops the merge commit)
    const theirs3 = await commitAndPushIn(s, other, { 'd.txt': 'd\n' });
    const mine2 = await commitHere(s, 'm2.txt', 'm2\n');
    const rebased = ok(await client.call('pull.run', { repoId: s.repoId, mode: 'rebase' }));
    expect(rebased.value).toMatchObject({ strategy: 'rebase', status: 'rebased' });
    expect(await s.git(['log', '-1', '--format=%s'])).toBe('mine m2.txt');
    expect(await s.git(['rev-list', '--merges', `${theirs3}..HEAD`])).toBe('');
    await s.git(['merge-base', '--is-ancestor', theirs3, 'HEAD']);
    const rebasedHead = await rev(s, 'HEAD');

    // the rebasing pull is undoable and redoable through the API
    ok(await client.call('undo.undo', { repoId: s.repoId }));
    expect(await rev(s, 'HEAD')).toBe(mine2);
    ok(await client.call('undo.redo', { repoId: s.repoId }));
    expect(await rev(s, 'HEAD')).toBe(rebasedHead);

    // push the result
    const pushed = ok(await client.call('push.run', { repoId: s.repoId }));
    expect(pushed.value.updates[0]).toMatchObject({
      dst: 'refs/heads/main',
      status: 'fastForward',
    });
    expect(await rev(s, 'main', s.bare)).toBe(rebasedHead);

    // the local steps are journaled; a push changes only the remote and is not undoable,
    // so it leaves no journal entry
    const kinds = ok(await client.call('undo.entries', { repoId: s.repoId })).entries.map(
      (e) => e.type,
    );
    for (const k of ['remote.add', 'fetch', 'pull']) expect(kinds, k).toContain(k);
    expect(kinds).not.toContain('push');
  });

  it('force-with-lease: a stale lease is refused; after a fetch the lease push succeeds', async () => {
    const s = await setup(kind);
    const { client } = s.f;
    const other = await cloneOther(s, `lease-${kind}`);
    const theirs = await commitAndPushIn(s, other, { 't.txt': 't\n' });
    await commitHere(s, 'm.txt', 'm\n');

    const rejected = await client.call('push.run', { repoId: s.repoId });
    expect(codeOf(rejected)).toBe('NonFastForward');
    expect(rejected).toMatchObject({ error: { details: { suggestion: 'forceWithLease' } } });

    const stale = await client.call('push.run', {
      repoId: s.repoId,
      force: 'lease',
      expect: await rev(s, 'refs/remotes/origin/main'),
    });
    expect(codeOf(stale)).toBe('StaleInfo');
    expect(await rev(s, 'main', s.bare)).toBe(theirs);

    ok(await client.call('fetch.run', { repoId: s.repoId }));
    const forced = ok(
      await client.call('push.run', { repoId: s.repoId, force: 'lease', expect: theirs }),
    );
    expect(forced.value).toMatchObject({ forced: true });
    expect(await rev(s, 'main', s.bare)).toBe(await rev(s, 'HEAD'));
  });

  it('clones a local bare repository and opens the clone', async () => {
    const s = await setup(kind, ['network.progress']);
    const dest = join(dirname(s.repo.path), `${basename(s.repo.path)}-clone-${kind}`);
    const cloned = ok(
      await s.f.client.call(
        'clone.run',
        { url: fileUrl(s.bare), dest },
        { correlationId: `clone-${kind}` },
      ),
    );
    expect(cloned.kinds).toEqual(['full']);
    expect(existsSync(join(dest, '.git'))).toBe(true);
    expect(await readFile(join(dest, 'a.txt'), 'utf8')).toBe('a\n');
    // The clone is a repository like any other: open it and read its refs.
    const id = await s.f.open(dest);
    const refs = ok(await s.f.client.call('refs.list', { repoId: id }));
    expect(JSON.stringify(refs)).toContain('refs/remotes/origin/main');
    // Progress reached the client (first and last events at least).
    expect(s.f.events.some((e) => e.name === 'network.progress')).toBe(true);
  });

  it('cancelling a running fetch kills git; the repository stays valid and the next fetch works', async () => {
    const s = await setup(kind);
    const other = await cloneOther(s, `cancel-${kind}`);
    const theirs = await commitAndPushIn(s, other, { 'x.txt': 'x\n' });
    await s.git(['config', 'remote.origin.uploadpack', 'sleep 3; git upload-pack']);
    const started = Date.now();
    const pending = s.f.client.call('fetch.run', { repoId: s.repoId }, { requestId: `f-${kind}` });
    setTimeout(() => {
      s.f.client.cancel(`f-${kind}`);
    }, 300);
    expect(codeOf(await pending)).toBe('Cancelled');
    expect(Date.now() - started).toBeLessThan(2500);
    await s.git(['config', '--unset', 'remote.origin.uploadpack']);
    await s.git(['fsck', '--no-progress']);
    ok(await s.f.client.call('fetch.run', { repoId: s.repoId }));
    expect(await rev(s, 'refs/remotes/origin/main')).toBe(theirs);
  });
});

describe.each(transportKinds)('credentials through createCore over %s', (kind) => {
  const user = 'e2e-user';
  const password = 'fake-e2e-password-0001';

  async function overHttp(): Promise<Setup & { url: string; prompts: { requestId: string }[] }> {
    const s = await setup(kind, ['credential.requested', 'credential.resolved']);
    const server = await startHttpGitServer({
      git: iso.git,
      root: dirname(s.bare),
      env: iso.env,
      user,
      password,
    });
    cleanup.push(() => server.close());
    const url = `${server.url}/${basename(s.bare)}`;
    await s.git(['remote', 'set-url', 'origin', url]);
    const prompts: { requestId: string }[] = [];
    s.f.client.on('credential.requested', (e) => {
      prompts.push(e);
    });
    return { ...s, url, prompts };
  }

  it('a wrong password is AuthFailed and is never echoed to the client or the logs', async () => {
    const s = await overHttp();
    s.f.client.on('credential.requested', (e) => {
      void s.f.client.call('credential.respond', {
        requestId: e.requestId,
        answer: { username: user, password: 'fake-wrong-password-0002' },
      });
    });
    const res = await s.f.client.call('fetch.run', { repoId: s.repoId });
    expect(codeOf(res)).toBe('AuthFailed');
    expect(JSON.stringify(res)).not.toContain('fake-wrong-password-0002');
    expect(JSON.stringify(s.f.sink.records)).not.toContain('fake-wrong-password-0002');
    expect(s.prompts.length).toBeGreaterThan(0);
  });

  it('declining the prompt fails with AuthFailed', async () => {
    const s = await overHttp();
    s.f.client.on('credential.requested', (e) => {
      void s.f.client.call('credential.respond', { requestId: e.requestId, answer: null });
    });
    expect(codeOf(await s.f.client.call('fetch.run', { repoId: s.repoId }))).toBe('AuthFailed');
    expect(ok(await s.f.client.call('credential.pending', {})).requests).toEqual([]);
  });

  it('remembered credentials stay in the session store: nothing reaches disk or the user helpers', async () => {
    const s = await overHttp();
    s.f.client.on('credential.requested', (e) => {
      void s.f.client.call('credential.respond', {
        requestId: e.requestId,
        answer: { username: user, password, remember: 'session' },
      });
    });
    ok(await s.f.client.call('fetch.run', { repoId: s.repoId }));
    const asked = s.prompts.length;
    expect(asked).toBeGreaterThan(0);
    ok(await s.f.client.call('fetch.run', { repoId: s.repoId }));
    expect(s.prompts.length).toBe(asked);
    expect(ok(await s.f.client.call('credential.remembered', {})).keys).toEqual(['host:127.0.0.1']);

    // Isolation: the password is in no file of the isolated HOME, the app data or the repo config.
    const files = async (dir: string): Promise<string[]> => {
      const out: string[] = [];
      for (const e of await readdir(dir, { withFileTypes: true, recursive: true })) {
        if (e.isFile()) out.push(join(e.parentPath, e.name));
      }
      return out;
    };
    for (const dir of [iso.home, s.f.appDataDir, join(s.repo.path, '.git')]) {
      for (const file of await files(dir)) {
        const text = await readFile(file, 'latin1');
        expect(text.includes(password), file).toBe(false);
      }
    }
    expect(existsSync(join(iso.home, '.git-credentials'))).toBe(false);
    expect(JSON.stringify(s.f.events)).not.toContain(password);
    expect(JSON.stringify(s.f.sink.records)).not.toContain(password);

    ok(await s.f.client.call('credential.forgetAll', {}));
    expect(ok(await s.f.client.call('credential.remembered', {})).keys).toEqual([]);
  });
});
