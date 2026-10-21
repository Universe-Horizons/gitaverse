import { describe, expect, it } from 'vitest';

import { secret, type Result } from '@git-averse/kernel';
import {
  ControllableProcessSpawner,
  FakeClock,
  FakeEnv,
  FakeProcessSpawner,
  InMemoryDocumentStore,
} from '@git-averse/testing';

import { GitCredentialStore, REMEMBERED_HOSTS_DOCUMENT } from './index.js';

const decode = (b: Uint8Array): string => new TextDecoder().decode(b);
const valueOf = <T>(r: Result<T>): T => {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}`);
  return r.value;
};
const errOf = (r: Result<unknown>) => {
  if (r.ok) throw new Error('expected Err');
  return r.error;
};

function setup(
  vars: Record<string, string> = {},
  opts: ConstructorParameters<typeof GitCredentialStore>[1] = {},
) {
  const spawner = new FakeProcessSpawner();
  const documents = new InMemoryDocumentStore();
  const env = new FakeEnv({ vars: { PATH: '/usr/bin', HOME: '/home/test', ...vars } });
  const store = new GitCredentialStore({ spawner, env, documents }, opts);
  return { spawner, documents, env, store };
}

const isVerb = (verb: string) => (s: { args: readonly string[] }) => s.args[1] === verb;
const ann = {
  protocol: 'https',
  host: 'example.org',
  username: 'ann',
  password: secret('hunter2-pw'),
};

describe('GitCredentialStore.fill', () => {
  it('frames the request on stdin and parses the answer', async () => {
    const { spawner, store } = setup();
    spawner
      .on(isVerb('fill'))
      .stdout('protocol=https\nhost=example.org\npath=acme/r.git\nusername=ann\npassword=s3cret\n');
    const c = valueOf(await store.fill('https://example.org/acme/r.git'));
    expect(c).toMatchObject({ username: 'ann', password: 's3cret', host: 'example.org' });
    const call = spawner.calls[0];
    expect(call?.spec.executable).toBe('git');
    expect(call?.args).toEqual(['credential', 'fill']);
    expect(decode(call?.stdin ?? new Uint8Array())).toBe(
      'protocol=https\nhost=example.org\npath=acme/r.git\n\n',
    );
  });

  it('the child environment never prompts, is deterministic and keeps the allowlisted host environment', async () => {
    const { spawner, store } = setup({
      GIT_TERMINAL_PROMPT: '1',
      LC_ALL: 'de_DE',
      GIT_SSH_COMMAND: 'ssh -i k',
      GIT_ASKPASS: '/usr/bin/ksshaskpass',
      DBUS_SESSION_BUS_ADDRESS: 'unix:path=/run/bus',
      HTTPS_PROXY: 'http://proxy.example:3128',
    });
    spawner.on(isVerb('fill')).stdout('password=pw-long-enough\n');
    await store.fill('https://example.org/');
    expect(spawner.calls[0]?.spec.env).toEqual({
      PATH: '/usr/bin',
      HOME: '/home/test',
      GIT_TERMINAL_PROMPT: '0',
      LC_ALL: 'C',
      GIT_SSH_COMMAND: 'ssh -i k',
      GIT_ASKPASS: '/usr/bin/ksshaskpass',
      DBUS_SESSION_BUS_ADDRESS: 'unix:path=/run/bus',
      HTTPS_PROXY: 'http://proxy.example:3128',
    });
  });

  it('variables that redirect git or leak through traces are never inherited (ADR-0002 allowlist)', async () => {
    const { spawner, store } = setup({
      GIT_DIR: '/elsewhere/.git',
      GIT_WORK_TREE: '/elsewhere',
      GIT_CONFIG_PARAMETERS: "'credential.helper'='!evil'",
      GIT_CONFIG_COUNT: '1',
      GIT_CONFIG_KEY_0: 'credential.helper',
      GIT_CONFIG_VALUE_0: '!evil',
      GIT_CONFIG_GLOBAL: '/elsewhere/gitconfig',
      GIT_EXEC_PATH: '/elsewhere/libexec',
      GIT_TRACE: '1',
      GIT_TRACE_CURL: '/tmp/trace',
      UNRELATED: 'x',
      TMPDIR: 'bad\0value',
    });
    spawner.on(isVerb('fill')).stdout('password=pw-long-enough\n');
    await store.fill('https://example.org/');
    expect(Object.keys(spawner.calls[0]?.spec.env ?? {}).sort()).toEqual([
      'GIT_TERMINAL_PROMPT',
      'HOME',
      'LC_ALL',
      'PATH',
    ]);
  });

  it('explicit extras replace inherited variables but never the pinned ones', async () => {
    const { spawner, store } = setup(
      { GIT_ASKPASS: '/usr/bin/ksshaskpass' },
      { env: { GIT_ASKPASS: '/bridge/askpass', GIT_TERMINAL_PROMPT: '1', LC_ALL: 'de_DE' } },
    );
    spawner.on(isVerb('fill')).stdout('password=pw-long-enough\n');
    await store.fill('https://example.org/');
    const env = spawner.calls[0]?.spec.env ?? {};
    expect(env['GIT_ASKPASS']).toBe('/bridge/askpass');
    expect(env['GIT_TERMINAL_PROMPT']).toBe('0');
    expect(env['LC_ALL']).toBe('C');
  });

  it('caller env wins (askpass bridge), cwd and program are honoured', async () => {
    const { spawner, store } = setup(
      {},
      { env: { GIT_ASKPASS: '/bridge/askpass' }, cwd: '/repo', program: '/opt/git' },
    );
    spawner.on(isVerb('fill')).stdout('password=pw-long-enough\n');
    await store.fill('https://example.org/');
    const spec = spawner.calls[0]?.spec;
    expect(spec?.env['GIT_ASKPASS']).toBe('/bridge/askpass');
    expect(spec?.cwd).toBe('/repo');
    expect(spec?.executable).toBe('/opt/git');
  });

  it('on Windows an inherited variable of another casing is replaced, not duplicated', async () => {
    const spawner = new FakeProcessSpawner();
    spawner.on(isVerb('fill')).stdout('password=pw-long-enough\n');
    const env = new FakeEnv({
      platform: 'win32',
      vars: { git_terminal_prompt: '1', Path: 'C:\\x', git_dir: 'C:\\elsewhere', Https_Proxy: 'p' },
    });
    await new GitCredentialStore({ spawner, env, documents: new InMemoryDocumentStore() }).fill(
      'https://example.org/',
    );
    const sent = spawner.calls[0]?.spec.env ?? {};
    expect(Object.keys(sent).filter((k) => k.toLowerCase() === 'git_terminal_prompt')).toEqual([
      'GIT_TERMINAL_PROMPT',
    ]);
    expect(sent['Path']).toBe('C:\\x');
    expect(sent['Https_Proxy']).toBe('p');
    expect(Object.keys(sent).some((k) => k.toUpperCase() === 'GIT_DIR')).toBe(false);
  });

  it('maps "terminal prompts disabled" to Ok(null)', async () => {
    const { spawner, store } = setup();
    spawner
      .on(isVerb('fill'))
      .stderr(
        "fatal: could not read Username for 'https://example.org': terminal prompts disabled\n",
      )
      .exit(128);
    expect(await store.fill('https://example.org/')).toEqual({ ok: true, value: null });
  });

  it('maps an empty answer (askpass said nothing) to Ok(null)', async () => {
    const { spawner, store } = setup();
    spawner.on(isVerb('fill')).stdout('protocol=https\nhost=example.org\nusername=\npassword=\n');
    expect(await store.fill('https://example.org/')).toEqual({ ok: true, value: null });
  });

  it('other failures are Io with exit code and redacted stderr tail', async () => {
    const { spawner, store } = setup();
    spawner
      .on(isVerb('fill'))
      .stderr('helper crashed: token=abc123 https://u:pass1234@h/x\n')
      .exit(3);
    const e = errOf(await store.fill('https://example.org/'));
    expect(e.code).toBe('Io');
    expect(e.details.exitCode).toBe(3);
    expect(JSON.stringify(e.details)).not.toContain('pass1234');
  });

  it('a signal death is Io, not null', async () => {
    const { spawner, store } = setup();
    spawner.on(isVerb('fill')).signal('SIGSEGV');
    expect(errOf(await store.fill('https://example.org/')).code).toBe('Io');
  });

  it('a missing git is NotFound', async () => {
    const { spawner, store } = setup();
    spawner.on(() => true).spawnError('NotFound');
    expect(errOf(await store.fill('https://example.org/')).code).toBe('NotFound');
  });

  it('another spawn failure is Io', async () => {
    const { spawner, store } = setup();
    spawner.on(() => true).spawnError('Io');
    expect(errOf(await store.fill('https://example.org/')).code).toBe('Io');
  });

  it('rejects a bad URL without spawning', async () => {
    const { spawner, store } = setup();
    expect(errOf(await store.fill('nope')).code).toBe('InvalidArgument');
    expect(spawner.calls).toHaveLength(0);
  });

  it('a URL with embedded credentials is passed as attributes, not argv', async () => {
    const { spawner, store } = setup();
    spawner.on(isVerb('fill')).stdout('password=pw-long-enough\n');
    await store.fill('https://ann:hunter2-pw@example.org/x');
    const call = spawner.calls[0];
    expect(JSON.stringify(call?.args)).not.toContain('hunter2');
    expect(decode(call?.stdin ?? new Uint8Array())).toContain('password=hunter2-pw\n');
  });

  it('cancellation: aborted before start', async () => {
    const { spawner, store } = setup();
    const ac = new AbortController();
    ac.abort();
    expect(errOf(await store.fill('https://example.org/', { signal: ac.signal })).code).toBe(
      'Cancelled',
    );
    expect(spawner.calls).toHaveLength(0);
  });

  it('cancellation: killing a hanging helper returns Cancelled', async () => {
    const { spawner, store } = setup();
    spawner.on(isVerb('fill')).hang();
    const ac = new AbortController();
    const p = store.fill('https://example.org/', { signal: ac.signal });
    await Promise.resolve();
    ac.abort();
    expect(errOf(await p).code).toBe('Cancelled');
    expect(spawner.calls[0]?.killed).toBe('tree');
  });

  it('a timeout with a clock fails with Timeout', async () => {
    const clock = new FakeClock();
    const spawner = new FakeProcessSpawner({ clock });
    spawner.on(isVerb('fill')).hang();
    const store = new GitCredentialStore({
      spawner,
      env: new FakeEnv(),
      documents: new InMemoryDocumentStore(),
      clock,
    });
    const p = store.fill('https://example.org/', { timeoutMs: 5000 });
    await Promise.resolve();
    await clock.advance(5001);
    expect(errOf(await p).code).toBe('Timeout');
  });

  it('survives output bigger than the capture limit', async () => {
    const { spawner, store } = setup();
    spawner.on(isVerb('fill')).stdout('x'.repeat(9 * 1024 * 1024));
    expect(errOf(await store.fill('https://example.org/')).code).toBe('Io');
  });

  it('handles a huge password (1 MiB)', async () => {
    const { spawner, store } = setup();
    const pw = 'p'.repeat(1024 * 1024);
    spawner.on(isVerb('fill')).stdout(`username=u\npassword=${pw}\n`);
    const c = valueOf(await store.fill('https://example.org/'));
    expect(c?.password?.length).toBe(pw.length);
  });
});

describe('GitCredentialStore.approve and reject', () => {
  it('approve frames the credential, keeps the secret out of argv and remembers the host', async () => {
    const { spawner, store, documents } = setup();
    spawner.on(isVerb('approve'));
    expect((await store.approve({ ...ann, path: 'a/b' })).ok).toBe(true);
    const call = spawner.calls[0];
    expect(call?.args).toEqual(['credential', 'approve']);
    expect(JSON.stringify(call?.spec)).not.toContain('"hunter2-pw"');
    expect(decode(call?.stdin ?? new Uint8Array())).toBe(
      'protocol=https\nhost=example.org\npath=a/b\nusername=ann\npassword=hunter2-pw\n\n',
    );
    const doc = await documents.read(REMEMBERED_HOSTS_DOCUMENT);
    expect(doc.ok && doc.value?.doc).toEqual({
      version: 1,
      entries: [{ protocol: 'https', host: 'example.org', path: 'a/b', username: 'ann' }],
    });
    expect(JSON.stringify(doc)).not.toContain('hunter2');
  });

  it('approve with missing parts or injection never spawns', async () => {
    const { spawner, store } = setup();
    expect(errOf(await store.approve({ protocol: 'https', host: 'h', username: 'a' })).code).toBe(
      'InvalidArgument',
    );
    expect(
      errOf(
        await store.approve({ protocol: 'https', host: 'h', password: secret('pw-long-enough') }),
      ).code,
    ).toBe('InvalidArgument');
    expect(errOf(await store.approve({ ...ann, username: 'a\nhost=evil' })).code).toBe(
      'InvalidArgument',
    );
    expect(spawner.calls).toHaveLength(0);
  });

  it('a failing helper makes approve fail and nothing is remembered', async () => {
    const { spawner, store, documents } = setup();
    spawner.on(isVerb('approve')).stderr('boom').exit(1);
    expect(errOf(await store.approve(ann)).code).toBe('Io');
    expect(documents.version(REMEMBERED_HOSTS_DOCUMENT)).toBeNull();
  });

  it('failing to persist the remembered list is reported', async () => {
    const { spawner, store, documents } = setup();
    spawner.on(isVerb('approve'));
    documents.failNext('write', 'Io');
    expect(errOf(await store.approve(ann)).code).toBe('Io');
  });

  it('reject sends what it was given and drops the matching remembered entry only', async () => {
    const { spawner, store, documents } = setup();
    spawner.on(isVerb('approve')).times(3);
    await store.approve(ann);
    await store.approve({ ...ann, username: 'bob' });
    await store.approve({ ...ann, host: 'other.org' });
    spawner.on(isVerb('reject'));
    expect(
      (await store.reject({ protocol: 'https', host: 'example.org', username: 'ann' })).ok,
    ).toBe(true);
    expect(spawner.calls[3]?.args).toEqual(['credential', 'reject']);
    expect(decode(spawner.calls[3]?.stdin ?? new Uint8Array())).toBe(
      'protocol=https\nhost=example.org\nusername=ann\n\n',
    );
    const list = valueOf(await store.rememberedHosts.list());
    expect(list.map((e) => `${e.host}/${e.username ?? ''}`)).toEqual([
      'example.org/bob',
      'other.org/ann',
    ]);
    expect(documents.version(REMEMBERED_HOSTS_DOCUMENT)).toBe(4);
  });

  it('reject without username forgets every remembered account of the host', async () => {
    const { spawner, store } = setup();
    spawner.on(isVerb('approve')).times(2);
    await store.approve(ann);
    await store.approve({ ...ann, username: 'bob' });
    spawner.on(isVerb('reject'));
    await store.reject({ protocol: 'https', host: 'example.org' });
    expect(valueOf(await store.rememberedHosts.list())).toEqual([]);
  });

  it('a failing reject keeps the entry', async () => {
    const { spawner, store } = setup();
    spawner.on(isVerb('approve'));
    await store.approve(ann);
    spawner.on(isVerb('reject')).exit(1);
    expect(errOf(await store.reject({ protocol: 'https', host: 'example.org' })).code).toBe('Io');
    expect(valueOf(await store.rememberedHosts.list())).toHaveLength(1);
  });

  it('an approve cancelled while git runs still remembers the host (git may have stored it)', async () => {
    const spawner = new ControllableProcessSpawner();
    const documents = new InMemoryDocumentStore();
    const store = new GitCredentialStore({ spawner, env: new FakeEnv(), documents });
    const ac = new AbortController();
    const p = store.approve(ann, { signal: ac.signal });
    const child = await spawner.next();
    child.exit(0);
    ac.abort();
    expect(errOf(await p).code).toBe('Cancelled');
    expect(valueOf(await store.rememberedHosts.list())).toEqual([
      { protocol: 'https', host: 'example.org', username: 'ann' },
    ]);
  });

  it('operations are serialised: the second spawn starts after the first exits', async () => {
    const spawner = new ControllableProcessSpawner();
    const store = new GitCredentialStore({
      spawner,
      env: new FakeEnv(),
      documents: new InMemoryDocumentStore(),
    });
    const p1 = store.approve(ann);
    const p2 = store.approve({ ...ann, username: 'bob' });
    await new Promise((r) => setTimeout(r, 5));
    expect(spawner.running.length).toBe(1);
    spawner.running[0]?.exit(0);
    await new Promise((r) => setTimeout(r, 5));
    expect(spawner.running.length).toBe(1);
    spawner.running[0]?.exit(0);
    expect((await p1).ok && (await p2).ok).toBe(true);
  });
});

describe('GitCredentialStore.forgetAll', () => {
  async function seeded(n: number) {
    const ctx = setup();
    ctx.spawner.on(isVerb('approve')).times(n);
    for (let i = 0; i < n; i++) await ctx.store.approve({ ...ann, host: `h${String(i)}.org` });
    return ctx;
  }

  it('rejects every remembered credential, with host and user but no password, and empties the list', async () => {
    const { spawner, store } = await seeded(3);
    spawner.on(isVerb('reject')).times(3);
    expect((await store.forgetAll()).ok).toBe(true);
    const rejects = spawner.calls.filter((c) => c.args[1] === 'reject');
    expect(rejects).toHaveLength(3);
    for (const [i, c] of rejects.entries()) {
      expect(decode(c.stdin)).toBe(`protocol=https\nhost=h${String(i)}.org\nusername=ann\n\n`);
    }
    expect(valueOf(await store.rememberedHosts.list())).toEqual([]);
  });

  it('is a no-op without remembered hosts', async () => {
    const { spawner, store } = setup();
    expect((await store.forgetAll()).ok).toBe(true);
    expect(spawner.calls).toHaveLength(0);
  });

  it('partial failure keeps the failed entries, removes the rest and names the hosts', async () => {
    const { spawner, store } = await seeded(3);
    spawner.on((s) => s.args[1] === 'reject').times(1);
    spawner
      .on((s) => s.args[1] === 'reject')
      .exit(1)
      .stderr('nope');
    spawner.on((s) => s.args[1] === 'reject').times(1);
    const e = errOf(await store.forgetAll());
    expect(e.code).toBe('Io');
    expect(e.details['hosts']).toEqual(['https://h1.org']);
    expect(valueOf(await store.rememberedHosts.list()).map((x) => x.host)).toEqual(['h1.org']);
    spawner.on(isVerb('reject'));
    expect((await store.forgetAll()).ok).toBe(true);
    expect(valueOf(await store.rememberedHosts.list())).toEqual([]);
  });

  it('cancellation between entries stops, keeps the remainder and reports Cancelled', async () => {
    const { spawner, store } = await seeded(3);
    const ac = new AbortController();
    spawner.on(isVerb('reject')).times(1);
    const wrapped = store.forgetAll({ signal: ac.signal });
    ac.abort();
    expect(errOf(await wrapped).code).toBe('Cancelled');
    expect(valueOf(await store.rememberedHosts.list()).length).toBeGreaterThan(0);
  });

  it('a spawn error mid-way (git vanished) is reported with the host and keeps the list', async () => {
    const { spawner, store } = await seeded(2);
    spawner
      .on(() => true)
      .spawnError('NotFound')
      .persist();
    const e = errOf(await store.forgetAll());
    expect(e.code).toBe('Io');
    expect(valueOf(await store.rememberedHosts.list())).toHaveLength(2);
  });
});
