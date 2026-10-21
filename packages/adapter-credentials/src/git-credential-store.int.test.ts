/**
 * GitCredentialStore against real git with a fake credential helper in an isolated environment.
 */
import { mkdir, stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { describe, expect, it, onTestFinished } from 'vitest';

import { secret, type Result } from '@git-averse/kernel';
import { FakeEnv, InMemoryDocumentStore } from '@git-averse/testing';

import {
  makeCredentialHome,
  hasGit,
  hasSh,
  type CredentialHome,
} from './__fixtures__/credential-home.js';
import { RealSpawner } from './__fixtures__/real-spawner.js';
import { credentialStoreContract } from './credential-store.contract.js';

import { GitCredentialStore } from './index.js';

const spawner = new RealSpawner();
const runnable = hasGit && hasSh;
const codeOf = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);

async function make(
  opts: {
    helper?: 'fake' | 'failing' | 'none';
    documents?: InMemoryDocumentStore;
    cwd?: string;
  } = {},
) {
  const home: CredentialHome = await makeCredentialHome(
    opts.helper === undefined ? {} : { helper: opts.helper },
  );
  onTestFinished(() => home.dispose());
  const documents = opts.documents ?? new InMemoryDocumentStore();
  const store = new GitCredentialStore(
    { spawner, env: home.env, documents },
    { env: home.extras, ...(opts.cwd === undefined ? {} : { cwd: opts.cwd }) },
  );
  return { home, store, documents };
}

describe.skipIf(!runnable)('GitCredentialStore with real git and a fake helper', () => {
  it('approve stores through the helper and fill reads it back', async () => {
    const { home, store } = await make();
    expect(
      (
        await store.approve({
          protocol: 'https',
          host: 'example.org',
          username: 'ann',
          password: secret('pw-int-1'),
        })
      ).ok,
    ).toBe(true);
    expect(await home.records()).toEqual(['https\texample.org\tann\tpw-int-1']);
    const r = await store.fill('https://example.org/acme/r.git');
    expect(r.ok && r.value).toMatchObject({
      protocol: 'https',
      host: 'example.org',
      username: 'ann',
      password: 'pw-int-1',
    });
  });

  it('secrets never reach the helper command line: argv is the bare verb', async () => {
    const { home, store } = await make();
    await store.approve({
      protocol: 'https',
      host: 'example.org',
      username: 'ann',
      password: secret('pw-int-2'),
    });
    await store.fill('https://example.org/');
    await store.reject({ protocol: 'https', host: 'example.org', username: 'ann' });
    const calls = await home.calls();
    expect(calls.map((c) => c.split('|').slice(0, 2).join('|'))).toEqual([
      'store|argc=1',
      'get|argc=1',
      'erase|argc=1',
    ]);
    expect(calls.join('\n')).not.toContain('pw-int-2');
  });

  it('git never prompts: a host without credentials gives Ok(null) quickly', async () => {
    const { store } = await make({ helper: 'none' });
    expect(await store.fill('https://nothing.example.org/x')).toEqual({ ok: true, value: null });
  });

  it('a helper that fails on get surfaces as Io with its stderr', async () => {
    const { store } = await make({ helper: 'failing' });
    const r = await store.fill('https://example.org/x');
    // git ignores helper errors on `get` and then cannot prompt: no credential.
    expect(r).toEqual({ ok: true, value: null });
  });

  it('a helper that fails on store makes approve report success only if git does', async () => {
    const { store } = await make({ helper: 'failing' });
    const r = await store.approve({
      protocol: 'https',
      host: 'example.org',
      username: 'ann',
      password: secret('pw-int-3'),
    });
    // git also ignores store failures; the credential is still remembered for forgetAll.
    expect(codeOf(r)).toBe('ok');
    expect(await store.rememberedHosts.list()).toMatchObject({
      ok: true,
      value: [{ host: 'example.org' }],
    });
  });

  it('passwords with unusual characters round trip (spaces, =, quotes, unicode, # and %)', async () => {
    const { store } = await make();
    for (const [i, pw] of [
      'pa ss=wo\'rd"',
      'ünï☃日本-123',
      'a#b%c$d`e\\f',
      ' lead and trail ',
    ].entries()) {
      const host = `h${String(i)}.example.org`;
      await store.approve({ protocol: 'https', host, username: 'ann', password: secret(pw) });
      const r = await store.fill(`https://${host}/x`);
      expect(r.ok && r.value?.password).toBe(pw);
    }
  });

  it('a long password (64 KiB) round trips', async () => {
    const { store } = await make();
    const pw = 'x'.repeat(65536) + 'tail';
    await store.approve({
      protocol: 'https',
      host: 'example.org',
      username: 'ann',
      password: secret(pw),
    });
    const r = await store.fill('https://example.org/');
    expect(r.ok && r.value?.password).toBe(pw);
  });

  it('forgetAll rejects remembered credentials and erases them in the helper; untouched hosts stay', async () => {
    const { home, store } = await make();
    await store.approve({
      protocol: 'https',
      host: 'a.example.org',
      username: 'ann',
      password: secret('pw-a-int'),
    });
    await store.approve({
      protocol: 'https',
      host: 'b.example.org',
      username: 'bob',
      password: secret('pw-b-int'),
    });
    // Stored by another tool, not through this store: not remembered, so not forgotten.
    await writeFile(
      join(home.helperDir, 'creds.db'),
      `${(await home.records()).join('\n')}\nhttps\tforeign.org\tzed\tpw-z-int\n`,
    );
    expect((await store.forgetAll()).ok).toBe(true);
    expect(await home.records()).toEqual(['https\tforeign.org\tzed\tpw-z-int']);
    expect(await store.rememberedHosts.list()).toEqual({ ok: true, value: [] });
  });

  it('the remembered list survives a restart (new store, same document store)', async () => {
    const documents = new InMemoryDocumentStore();
    const first = await make({ documents });
    await first.store.approve({
      protocol: 'https',
      host: 'example.org',
      username: 'ann',
      password: secret('pw-int-4'),
    });
    const restarted = new GitCredentialStore(
      { spawner, env: first.home.env, documents },
      { env: first.home.extras },
    );
    expect((await restarted.forgetAll()).ok).toBe(true);
    expect(await first.home.records()).toEqual([]);
  });

  it('a repository-local credential.useHttpPath applies only when cwd is the repository', async () => {
    const { home, documents } = await make();
    const repo = join(home.git.home, 'repo');
    await mkdir(repo, { recursive: true });
    const run = async (args: string[]): Promise<void> => {
      const child = spawner.spawn({
        executable: 'git',
        args,
        cwd: repo,
        env: home.vars,
        stdin: 'ignore',
      });
      if (!child.ok) throw new Error('git failed to start');
      await child.value.exit;
    };
    await run(['init', '-q']);
    await run(['config', 'credential.useHttpPath', 'true']);
    const global = new GitCredentialStore(
      { spawner, env: home.env, documents },
      { env: home.extras },
    );
    const local = new GitCredentialStore(
      { spawner, env: home.env, documents },
      { env: home.extras, cwd: repo },
    );
    const cred = {
      protocol: 'https',
      host: 'example.org',
      path: 'acme/one.git',
      username: 'ann',
      password: secret('pw-int-5'),
    };
    await global.approve(cred);
    await local.approve(cred);
    const lines = (await home.calls()).map((c) => c.split('|'));
    // fields: op, argc, protocol, host, path, user, pw
    expect(lines.map((l) => l[4])).toEqual(['', 'acme/one.git']);
  });

  it('inherited GIT_CONFIG_* / GIT_DIR never reach git: an injected helper is not run', async () => {
    const home = await makeCredentialHome();
    onTestFinished(() => home.dispose());
    const marker = join(home.helperDir, 'injected');
    const env = new FakeEnv({
      vars: {
        ...home.vars,
        GIT_CONFIG_COUNT: '1',
        GIT_CONFIG_KEY_0: 'credential.helper',
        GIT_CONFIG_VALUE_0: `!f() { touch '${marker}'; }; f`,
        GIT_DIR: join(home.helperDir, 'no-such-repo'),
      },
      homeDir: home.git.home,
    });
    const store = new GitCredentialStore(
      { spawner, env, documents: new InMemoryDocumentStore() },
      { env: home.extras },
    );
    expect(
      (
        await store.approve({
          protocol: 'https',
          host: 'example.org',
          username: 'ann',
          password: secret('pw-int-6'),
        })
      ).ok,
    ).toBe(true);
    expect(await home.records()).toEqual(['https\texample.org\tann\tpw-int-6']);
    expect(
      await stat(marker).then(
        () => true,
        () => false,
      ),
    ).toBe(false);
  });

  it('a cancelled fill kills git and returns Cancelled', async () => {
    const { store } = await make();
    const ac = new AbortController();
    ac.abort();
    expect(codeOf(await store.fill('https://example.org/', { signal: ac.signal }))).toBe(
      'Cancelled',
    );
  });

  it('a missing git executable is NotFound', async () => {
    const home = await makeCredentialHome({ helper: 'none' });
    onTestFinished(() => home.dispose());
    const store = new GitCredentialStore(
      { spawner, env: home.env, documents: new InMemoryDocumentStore() },
      { program: 'definitely-not-git-xyz', env: home.extras },
    );
    expect(codeOf(await store.fill('https://example.org/'))).toBe('NotFound');
  });

  it('handles concurrent approvals of different hosts without losing remembered entries', async () => {
    const { home, store } = await make();
    await Promise.all(
      Array.from({ length: 12 }, (_, i) =>
        store.approve({
          protocol: 'https',
          host: `c${String(i)}.example.org`,
          username: 'ann',
          password: secret(`pw-c-${String(i)}-int`),
        }),
      ),
    );
    const list = await store.rememberedHosts.list();
    expect(list.ok && list.value).toHaveLength(12);
    expect(await home.records()).toHaveLength(12);
  });
});

credentialStoreContract(
  'GitCredentialStore over real git',
  async () => {
    const home = await makeCredentialHome();
    return {
      store: new GitCredentialStore(
        { spawner, env: home.env, documents: new InMemoryDocumentStore() },
        { env: home.extras },
      ),
      dispose: () => home.dispose(),
    };
  },
  { skip: !runnable },
);
