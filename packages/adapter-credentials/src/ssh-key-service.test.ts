import { describe, expect, it } from 'vitest';

import { secret, type CallOptions, type Result } from '@git-averse/kernel';
import type { ChildProcessHandle, ProcessSpawnerPort, ProcessSpec } from '@git-averse/ports';
import { FakeEnv, FakeProcessSpawner, InMemoryFileSystem } from '@git-averse/testing';

import {
  PASSPHRASE_VARIABLE,
  SshKeyService,
  parseAgentList,
  resolveKeySpec,
  type AskpassFactory,
} from './index.js';

const ED = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGv7sa9zHp6ERWjNzQutNUKYCsqr8eJRePRccirihRot';
const ED_FPR = 'SHA256:erzVgcSEG42x5lyXezxGIfDE6iOTAxWFN0Y+d8kGx6c';
const dir = '/home/test/.ssh';

const valueOf = <T>(r: Result<T>): T => {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}`);
  return r.value;
};
const codeOf = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);

describe('resolveKeySpec', () => {
  it('applies defaults', () => {
    expect(valueOf(resolveKeySpec({}))).toEqual({
      type: 'ed25519',
      bits: undefined,
      name: 'id_ed25519',
      comment: undefined,
    });
    expect(valueOf(resolveKeySpec({ type: 'rsa' }))).toMatchObject({ bits: 3072, name: 'id_rsa' });
    expect(valueOf(resolveKeySpec({ type: 'ecdsa' }))).toMatchObject({
      bits: 256,
      name: 'id_ecdsa',
    });
  });

  it.each([
    [{ type: 'dsa' as never }, 'type'],
    [{ type: 'rsa' as const, bits: 1024 }, 'bits'],
    [{ type: 'rsa' as const, bits: 4096.5 }, 'bits'],
    [{ type: 'rsa' as const, bits: 99999 }, 'bits'],
    [{ type: 'ecdsa' as const, bits: 255 }, 'bits'],
    [{ name: '' }, 'name'],
    [{ name: '../evil' }, 'name'],
    [{ name: 'a/b' }, 'name'],
    [{ name: 'a\\b' }, 'name'],
    [{ name: '-oProxyCommand=x' }, 'name'],
    [{ name: '.hidden' }, 'name'],
    [{ name: 'a..b' }, 'name'],
    [{ name: 'key.pub' }, 'name'],
    [{ name: 'trailing.' }, 'name'],
    [{ name: 'x'.repeat(101) }, 'name'],
    [{ name: 'new\nline' }, 'name'],
    [{ comment: 'a\nb' }, 'comment'],
    [{ comment: 'a\u2028b' }, 'comment'],
    [{ comment: 'x'.repeat(257) }, 'comment'],
    [{ passphrase: secret('1234') }, 'passphrase'],
    [{ passphrase: secret('abcde\nfgh') }, 'passphrase'],
    [{ passphrase: secret('x'.repeat(1025)) }, 'passphrase'],
  ])('rejects %j (field %s)', (spec, field) => {
    const r = resolveKeySpec(spec);
    expect(codeOf(r)).toBe('InvalidArgument');
    expect(!r.ok && r.error.details['field']).toBe(field);
  });

  it('accepts unicode names, comments with shell metacharacters and an empty comment', () => {
    expect(codeOf(resolveKeySpec({ name: 'clé 日本', comment: 'a $(b) `c` ; | & "d"' }))).toBe(
      'ok',
    );
    expect(codeOf(resolveKeySpec({ name: 'k', comment: '' }))).toBe('ok');
    expect(codeOf(resolveKeySpec({ passphrase: secret('12345') }))).toBe('ok');
  });

  it('never echoes the passphrase in its error', () => {
    const r = resolveKeySpec({ passphrase: secret('abc\nsecret-xyz') });
    expect(JSON.stringify(r)).not.toContain('secret-xyz');
  });
});

describe('parseAgentList', () => {
  it('parses identities with spaces and parentheses in the comment', () => {
    expect(
      parseAgentList(
        `256 ${ED_FPR} golden@example (ED25519)\n3072 SHA256:abc my key (work) (RSA)\nThe agent has no identities.\n`,
      ),
    ).toEqual([
      { bits: 256, fingerprint: ED_FPR, comment: 'golden@example', type: 'ED25519' },
      { bits: 3072, fingerprint: 'SHA256:abc', comment: 'my key (work)', type: 'RSA' },
    ]);
  });

  it('handles CRLF, empty comments and garbage', () => {
    expect(parseAgentList('256 SHA256:x  (ED25519)\r\n')).toHaveLength(1);
    expect(parseAgentList('')).toEqual([]);
    expect(parseAgentList('Error connecting to agent: No such file or directory\n')).toEqual([]);
  });
});

/** Runs the real keygen's file effects against the in-memory file system. */
function fakeKeygen(fs: InMemoryFileSystem, opts: { fail?: boolean; privateText?: string } = {}) {
  const inner = new FakeProcessSpawner();
  const resp = inner.on((s) => s.executable === 'ssh-keygen');
  if (opts.fail === true) resp.stderr('ssh-keygen: boom\n').exit(1);
  const spawner: ProcessSpawnerPort = {
    spawn(spec: ProcessSpec, o?: CallOptions): Result<ChildProcessHandle> {
      const f = spec.args[spec.args.indexOf('-f') + 1];
      if (opts.fail !== true && f !== undefined) {
        fs.seed({
          [f]: opts.privateText ?? 'PRIVATE',
          [`${f}.pub`]: `${ED} ${spec.args[spec.args.indexOf('-C') + 1] ?? ''}\n`,
        });
      }
      return inner.spawn(spec, o);
    },
  };
  return { spawner, inner };
}

describe('SshKeyService.generate', () => {
  function setup(
    opts: { fail?: boolean; askpass?: AskpassFactory; vars?: Record<string, string> } = {},
  ) {
    const fs = new InMemoryFileSystem();
    const env = new FakeEnv({ vars: { PATH: '/usr/bin', ...opts.vars } });
    const { spawner, inner } = fakeKeygen(fs, opts);
    const svc = new SshKeyService(
      { spawner, env, fs },
      opts.askpass === undefined ? {} : { askpass: opts.askpass },
    );
    return { fs, env, inner, svc };
  }

  it('creates the pair under a staging name, then moves it into place', async () => {
    const { fs, inner, svc } = setup();
    const key = valueOf(await svc.generate({ name: 'work', comment: 'me@work' }));
    expect(key).toMatchObject({
      name: 'work',
      path: `${dir}/work`,
      comment: 'me@work',
      fingerprint: ED_FPR,
      hasPrivateKey: true,
    });
    const args = inner.calls[0]?.args ?? [];
    expect(args.slice(0, 3)).toEqual(['-q', '-t', 'ed25519']);
    expect(args).toContain('-N');
    expect(args[args.indexOf('-N') + 1]).toBe('');
    const staging = args[args.indexOf('-f') + 1] ?? '';
    expect(staging).toMatch(/\/home\/test\/\.ssh\/\.work\.new-[0-9a-f]{12}$/);
    expect(
      fs
        .list()
        .filter((e) => e.kind === 'file')
        .map((e) => e.path),
    ).toEqual([`${dir}/work`, `${dir}/work.pub`]);
    expect(fs.peekText(`${dir}/work`)).toBe('PRIVATE');
    expect(fs.list().some((e) => e.path.includes('.new-'))).toBe(false);
  });

  it('passes type, bits and the comment as separate arguments (no shell, no injection)', async () => {
    const { inner, svc } = setup();
    await svc.generate({ type: 'rsa', bits: 4096, name: 'r', comment: '$(rm -rf ~) `x` ; "q"' });
    const args = inner.calls[0]?.args ?? [];
    expect(args.slice(0, 5)).toEqual(['-q', '-t', 'rsa', '-b', '4096']);
    expect(args[args.indexOf('-C') + 1]).toBe('$(rm -rf ~) `x` ; "q"');
    expect(inner.calls[0]?.spec.stdin).toBeInstanceOf(Uint8Array);
  });

  it('an ecdsa key passes its curve size', async () => {
    const { inner, svc } = setup();
    await svc.generate({ type: 'ecdsa', bits: 384, name: 'e' });
    expect(inner.calls[0]?.args.slice(0, 5)).toEqual(['-q', '-t', 'ecdsa', '-b', '384']);
  });

  it('refuses to overwrite an existing key (private or public half)', async () => {
    const { fs, inner, svc } = setup();
    fs.seed({ [`${dir}/work`]: 'old' });
    expect(codeOf(await svc.generate({ name: 'work' }))).toBe('WouldOverwrite');
    fs.seed({ [`${dir}/other.pub`]: `${ED}\n` });
    expect(codeOf(await svc.generate({ name: 'other' }))).toBe('WouldOverwrite');
    expect(inner.calls).toHaveLength(0);
    expect(fs.peekText(`${dir}/work`)).toBe('old');
  });

  it('overwrite replaces the pair', async () => {
    const { fs, svc } = setup();
    fs.seed({ [`${dir}/work`]: 'old', [`${dir}/work.pub`]: `${ED} old\n` });
    const key = valueOf(await svc.generate({ name: 'work', overwrite: true, comment: 'new' }));
    expect(key.comment).toBe('new');
    expect(fs.peekText(`${dir}/work`)).toBe('PRIVATE');
  });

  it('a failing ssh-keygen leaves ~/.ssh untouched (including a pre-existing key under overwrite)', async () => {
    const { fs, svc } = setup({ fail: true });
    fs.seed({ [`${dir}/work`]: 'old', [`${dir}/work.pub`]: `${ED} old\n` });
    const r = await svc.generate({ name: 'work', overwrite: true });
    expect(codeOf(r)).toBe('Io');
    expect(!r.ok && r.error.details.exitCode).toBe(1);
    expect(
      fs
        .list()
        .filter((e) => e.kind === 'file')
        .map((e) => e.path)
        .sort(),
    ).toEqual([`${dir}/work`, `${dir}/work.pub`]);
    expect(fs.peekText(`${dir}/work`)).toBe('old');
  });

  it('cleans staging files when cancelled while ssh-keygen runs', async () => {
    const fs = new InMemoryFileSystem();
    const inner = new FakeProcessSpawner();
    inner.on(() => true).hang();
    const ac = new AbortController();
    const spawner: ProcessSpawnerPort = {
      spawn(spec, o) {
        const f = spec.args[spec.args.indexOf('-f') + 1] ?? '';
        fs.seed({ [f]: 'half' });
        return inner.spawn(spec, o);
      },
    };
    const svc = new SshKeyService({ spawner, env: new FakeEnv(), fs });
    const p = svc.generate({ name: 'k' }, { signal: ac.signal });
    await new Promise((r) => setTimeout(r, 5));
    ac.abort();
    expect(codeOf(await p)).toBe('Cancelled');
    expect(fs.list().filter((e) => e.kind === 'file')).toEqual([]);
  });

  it('is cancelled before doing anything when the signal is already aborted', async () => {
    const { inner, svc } = setup();
    const ac = new AbortController();
    ac.abort();
    expect(codeOf(await svc.generate({}, { signal: ac.signal }))).toBe('Cancelled');
    expect(inner.calls).toHaveLength(0);
  });

  it('rejects an invalid spec without touching the file system', async () => {
    const { fs, inner, svc } = setup();
    expect(codeOf(await svc.generate({ name: '../x' }))).toBe('InvalidArgument');
    expect(fs.list()).toEqual([]);
    expect(inner.calls).toHaveLength(0);
  });

  it('a missing ssh-keygen is NotFound and leaves nothing behind', async () => {
    const fs = new InMemoryFileSystem();
    const inner = new FakeProcessSpawner();
    inner.on(() => true).spawnError('NotFound');
    const svc = new SshKeyService({ spawner: inner, env: new FakeEnv(), fs });
    expect(codeOf(await svc.generate({ name: 'k' }))).toBe('NotFound');
    expect(fs.list().filter((e) => e.kind === 'file')).toEqual([]);
  });

  it('reports a file system failure while moving the key into place and rolls back', async () => {
    const { fs, svc } = setup();
    fs.failNext('rename', 'Io');
    expect(codeOf(await svc.generate({ name: 'k' }))).toBe('Io');
    expect(fs.list().filter((e) => e.kind === 'file')).toEqual([]);
  });

  it('removes the new private key when the public half cannot be moved', async () => {
    const { fs, svc } = setup();
    // First rename (private) succeeds, the second one fails.
    const original = fs.rename.bind(fs);
    let n = 0;
    fs.rename = (a, b, o) =>
      ++n === 2
        ? Promise.resolve({ ok: false, error: { code: 'Io' } as never })
        : original(a, b, o);
    expect(codeOf(await svc.generate({ name: 'k' }))).toBe('Io');
    expect(fs.list().filter((e) => e.kind === 'file')).toEqual([]);
  });

  it('overwrite: when the new public half cannot be moved, the old pair is restored', async () => {
    const { fs, svc } = setup();
    fs.seed({ [`${dir}/work`]: 'old', [`${dir}/work.pub`]: `${ED} old\n` });
    const original = fs.rename.bind(fs);
    fs.rename = (a, b, o) =>
      a.endsWith('.pub') && b === `${dir}/work.pub` && !a.includes('.old')
        ? Promise.resolve({ ok: false, error: { code: 'Io' } as never })
        : original(a, b, o);
    expect(codeOf(await svc.generate({ name: 'work', overwrite: true }))).toBe('Io');
    expect(
      fs
        .list()
        .filter((e) => e.kind === 'file')
        .map((e) => e.path)
        .sort(),
    ).toEqual([`${dir}/work`, `${dir}/work.pub`]);
    expect(fs.peekText(`${dir}/work`)).toBe('old');
    expect(fs.peekText(`${dir}/work.pub`)).toBe(`${ED} old\n`);
  });

  it('overwrite: failing to set the old pair aside changes nothing', async () => {
    const { fs, svc } = setup();
    fs.seed({ [`${dir}/work`]: 'old', [`${dir}/work.pub`]: `${ED} old\n` });
    const original = fs.rename.bind(fs);
    fs.rename = (a, b, o) =>
      a === `${dir}/work.pub`
        ? Promise.resolve({ ok: false, error: { code: 'Io' } as never })
        : original(a, b, o);
    expect(codeOf(await svc.generate({ name: 'work', overwrite: true }))).toBe('Io');
    expect(
      fs
        .list()
        .filter((e) => e.kind === 'file')
        .map((e) => e.path)
        .sort(),
    ).toEqual([`${dir}/work`, `${dir}/work.pub`]);
    expect(fs.peekText(`${dir}/work`)).toBe('old');
  });

  it('overwrite of a lone public key leaves no backup behind on success', async () => {
    const { fs, svc } = setup();
    fs.seed({ [`${dir}/work.pub`]: `${ED} old\n` });
    expect(codeOf(await svc.generate({ name: 'work', overwrite: true, comment: 'new' }))).toBe(
      'ok',
    );
    expect(
      fs
        .list()
        .filter((e) => e.kind === 'file')
        .map((e) => e.path)
        .sort(),
    ).toEqual([`${dir}/work`, `${dir}/work.pub`]);
    expect(fs.peekText(`${dir}/work.pub`)).toBe(`${ED} new\n`);
  });

  it('a passphrase goes through an askpass script and the environment, never argv', async () => {
    const created: string[] = [];
    const disposed: string[] = [];
    const askpass: AskpassFactory = (tmp, platform) => {
      expect(tmp).toBe('/tmp');
      expect(platform).toBe('linux');
      created.push('/tmp/askpass.sh');
      return Promise.resolve({
        ok: true,
        value: {
          path: '/tmp/askpass.sh',
          dispose: () => {
            disposed.push('/tmp/askpass.sh');
            return Promise.resolve();
          },
        },
      });
    };
    const { inner, svc } = setup({
      askpass,
      vars: { DISPLAY: ':7', [PASSPHRASE_VARIABLE]: 'stale' },
    });
    valueOf(await svc.generate({ name: 'p', passphrase: secret('correct horse battery') }));
    const spec = inner.calls[0]?.spec;
    expect(JSON.stringify(spec?.args)).not.toContain('correct horse');
    expect(spec?.args).not.toContain('-N');
    expect(spec?.env['SSH_ASKPASS']).toBe('/tmp/askpass.sh');
    expect(spec?.env['SSH_ASKPASS_REQUIRE']).toBe('force');
    expect(spec?.env['DISPLAY']).toBe(':7');
    expect(spec?.env[PASSPHRASE_VARIABLE]).toBe('correct horse battery');
    expect(disposed).toEqual(created);
  });

  it('sets DISPLAY for old OpenSSH only when missing and disposes the script on failure', async () => {
    let disposed = 0;
    const askpass: AskpassFactory = () =>
      Promise.resolve({
        ok: true,
        value: { path: '/a', dispose: () => ((disposed += 1), Promise.resolve()) },
      });
    const { inner, svc } = setup({ fail: true, askpass });
    expect(codeOf(await svc.generate({ name: 'p', passphrase: secret('12345678') }))).toBe('Io');
    expect(inner.calls[0]?.spec.env['DISPLAY']).toBe(':0');
    expect(disposed).toBe(1);
  });

  it('an askpass failure aborts before spawning', async () => {
    const askpass: AskpassFactory = () =>
      Promise.resolve({ ok: false, error: { code: 'Io' } as never });
    const { inner, svc } = setup({ askpass });
    expect(codeOf(await svc.generate({ name: 'p', passphrase: secret('12345678') }))).toBe('Io');
    expect(inner.calls).toHaveLength(0);
  });

  it('never sets or alters GIT_SSH_COMMAND', async () => {
    const withIt = setup({ vars: { GIT_SSH_COMMAND: 'ssh -F /my/config' } });
    await withIt.svc.generate({ name: 'k' });
    expect(withIt.inner.calls[0]?.spec.env['GIT_SSH_COMMAND']).toBe('ssh -F /my/config');
    const without = setup();
    await without.svc.generate({ name: 'k' });
    expect(without.inner.calls[0]?.spec.env).not.toHaveProperty('GIT_SSH_COMMAND');
  });
});

describe('SshKeyService.agentStatus', () => {
  const SSH_ADD_OK = `256 ${ED_FPR} golden@example (ED25519)\n`;

  function setup(
    platform: 'linux' | 'darwin' | 'win32',
    vars: Record<string, string> = {},
    fsInit?: (fs: InMemoryFileSystem) => void,
  ) {
    const spawner = new FakeProcessSpawner();
    const fs = new InMemoryFileSystem(platform === 'win32' ? { windows: true } : {});
    fsInit?.(fs);
    const env = new FakeEnv({ platform, vars });
    return { spawner, fs, svc: new SshKeyService({ spawner, env, fs }) };
  }
  const isAdd = (s: { executable: string }) => s.executable === 'ssh-add';

  it.each(['linux', 'darwin'] as const)('%s: no SSH_AUTH_SOCK means no agent', async (p) => {
    const { spawner, svc } = setup(p);
    const st = valueOf(await svc.agentStatus());
    expect(st).toEqual({ platform: p, agents: [], available: false, usesPlink: false });
    expect(spawner.calls).toHaveLength(0);
  });

  it('SSH_AUTH_SOCK with a live agent lists identities', async () => {
    const { spawner, svc } = setup('linux', { SSH_AUTH_SOCK: '/run/agent.sock' }, (fs) => {
      fs.seed({ '/run/agent.sock': '' });
    });
    spawner.on(isAdd).stdout(SSH_ADD_OK);
    const st = valueOf(await svc.agentStatus());
    expect(st.available).toBe(true);
    expect(st.agents).toEqual([
      {
        kind: 'ssh-agent',
        running: true,
        socket: '/run/agent.sock',
        keys: [{ bits: 256, fingerprint: ED_FPR, comment: 'golden@example', type: 'ED25519' }],
      },
    ]);
    expect(spawner.calls[0]?.args).toEqual(['-l', '-E', 'sha256']);
  });

  it('an agent without identities is running with an empty list (ssh-add exit 1)', async () => {
    const { spawner, svc } = setup('linux', { SSH_AUTH_SOCK: '/s' }, (fs) => {
      fs.seed({ '/s': '' });
    });
    spawner.on(isAdd).stdout('The agent has no identities.\n').exit(1);
    const st = valueOf(await svc.agentStatus());
    expect(st.agents[0]).toMatchObject({ running: true, keys: [] });
  });

  it('a stale SSH_AUTH_SOCK (no such socket) is reported as not running without spawning', async () => {
    const { spawner, svc } = setup('linux', { SSH_AUTH_SOCK: '/gone.sock' });
    const st = valueOf(await svc.agentStatus());
    expect(st.available).toBe(false);
    expect(st.agents[0]).toMatchObject({
      kind: 'ssh-agent',
      running: false,
      socket: '/gone.sock',
      keys: null,
    });
    expect(spawner.calls).toHaveLength(0);
  });

  it('ssh-add exit 2 (cannot connect) means not running', async () => {
    const { spawner, svc } = setup('linux', { SSH_AUTH_SOCK: '/s' }, (fs) => {
      fs.seed({ '/s': '' });
    });
    spawner.on(isAdd).stderr('Error connecting to agent: Connection refused\n').exit(2);
    expect(valueOf(await svc.agentStatus()).agents[0]).toMatchObject({
      running: false,
      keys: null,
    });
  });

  it('a missing ssh-add still reports the existing socket as running, keys unknown', async () => {
    const { spawner, svc } = setup('linux', { SSH_AUTH_SOCK: '/s' }, (fs) => {
      fs.seed({ '/s': '' });
    });
    spawner.on(isAdd).spawnError('NotFound');
    expect(valueOf(await svc.agentStatus()).agents[0]).toMatchObject({ running: true, keys: null });
  });

  it('reports GIT_SSH_COMMAND verbatim and ignores an empty one', async () => {
    const a = setup('linux', { GIT_SSH_COMMAND: 'ssh -i ~/.ssh/work -o IdentitiesOnly=yes' });
    expect(valueOf(await a.svc.agentStatus()).gitSshCommand).toBe(
      'ssh -i ~/.ssh/work -o IdentitiesOnly=yes',
    );
    const b = setup('linux', { GIT_SSH_COMMAND: '' });
    expect(valueOf(await b.svc.agentStatus())).not.toHaveProperty('gitSshCommand');
  });

  it.each([
    ['C:\\Program Files\\PuTTY\\plink.exe', true],
    ['plink', true],
    ['C:\\TortoiseGit\\bin\\TortoisePlink.exe', true],
    ['/usr/bin/ssh', false],
    ['/opt/plinker', false],
  ])('GIT_SSH=%s -> usesPlink %s', async (gitSsh, expected) => {
    const { svc } = setup('linux', { GIT_SSH: gitSsh });
    expect(valueOf(await svc.agentStatus()).usesPlink).toBe(expected);
  });

  describe('windows', () => {
    const isSc = (s: { executable: string }) => s.executable === 'sc.exe';
    const isTasklist = (s: { executable: string }) => s.executable === 'tasklist.exe';

    it('OpenSSH agent running (service + keys) and Pageant absent', async () => {
      const { spawner, svc } = setup('win32');
      spawner.on(isAdd).stdout(SSH_ADD_OK);
      spawner
        .on(isSc)
        .stdout('SERVICE_NAME: ssh-agent\r\n        STATE              : 4  RUNNING\r\n');
      spawner
        .on(isTasklist)
        .stdout('INFO: No tasks are running which match the specified criteria.\r\n');
      const st = valueOf(await svc.agentStatus());
      expect(st.agents).toEqual([
        {
          kind: 'windows-openssh',
          running: true,
          keys: [{ bits: 256, fingerprint: ED_FPR, comment: 'golden@example', type: 'ED25519' }],
          service: 'running',
        },
      ]);
    });

    it('service stopped: not running, with the reason', async () => {
      const { spawner, svc } = setup('win32');
      spawner.on(isAdd).stderr('Error connecting to agent: No such file or directory\r\n').exit(2);
      spawner.on(isSc).stdout('STATE              : 1  STOPPED\r\n');
      spawner.on(isTasklist).stdout('');
      const st = valueOf(await svc.agentStatus());
      expect(st.agents[0]).toMatchObject({
        kind: 'windows-openssh',
        running: false,
        service: 'stopped',
      });
      expect(st.available).toBe(false);
    });

    it('service not installed', async () => {
      const { spawner, svc } = setup('win32');
      spawner.on(isAdd).spawnError('NotFound');
      spawner
        .on(isSc)
        .stderr(
          '[SC] EnumQueryServicesStatus:OpenService FAILED 1060:\r\nThe specified service does not exist as an installed service.\r\n',
        )
        .exit(1060);
      spawner.on(isTasklist).stdout('');
      expect(valueOf(await svc.agentStatus()).agents[0]).toMatchObject({
        running: false,
        service: 'not-installed',
      });
    });

    it('ssh-add missing but the service runs: running, keys unknown', async () => {
      const { spawner, svc } = setup('win32');
      spawner.on(isAdd).spawnError('NotFound');
      spawner.on(isSc).stdout('STATE              : 4  RUNNING\r\n');
      spawner.on(isTasklist).stdout('');
      expect(valueOf(await svc.agentStatus()).agents[0]).toMatchObject({
        running: true,
        keys: null,
        service: 'running',
      });
    });

    it('ssh-add failing to start for another reason is not an error', async () => {
      const { spawner, svc } = setup('win32');
      spawner.on(isAdd).spawnError('Io');
      spawner.on(isSc).stdout('STATE              : 1  STOPPED\r\n');
      spawner.on(isTasklist).stdout('');
      const st = valueOf(await svc.agentStatus());
      expect(st.agents[0]).toMatchObject({ kind: 'windows-openssh', running: false, keys: null });
    });

    it('detects Pageant from the process list', async () => {
      const { spawner, svc } = setup('win32');
      spawner.on(isAdd).spawnError('NotFound');
      spawner.on(isSc).spawnError('NotFound');
      spawner.on(isTasklist).stdout('"pageant.exe","4321","Console","1","5,120 K"\r\n');
      const st = valueOf(await svc.agentStatus());
      expect(st.agents).toContainEqual({ kind: 'pageant', running: true, keys: null });
      expect(st.available).toBe(true);
    });

    it('a SSH_AUTH_SOCK on Windows (msys/cygwin agent) is probed with ssh-add', async () => {
      const { spawner, svc } = setup('win32', { SSH_AUTH_SOCK: '/tmp/ssh-x/agent.1' });
      spawner.on(isAdd).stdout(SSH_ADD_OK);
      spawner.on(isTasklist).stdout('');
      const st = valueOf(await svc.agentStatus());
      expect(st.agents[0]).toMatchObject({
        kind: 'windows-openssh',
        running: true,
        socket: '/tmp/ssh-x/agent.1',
      });
    });

    it('variable names are matched case-insensitively', async () => {
      const { spawner, svc } = setup('win32', {
        ssh_auth_sock: '/tmp/a',
        git_ssh_command: 'plink -x',
      });
      spawner.on(isAdd).stdout(SSH_ADD_OK);
      spawner.on(isTasklist).stdout('');
      const st = valueOf(await svc.agentStatus());
      expect(st.gitSshCommand).toBe('plink -x');
      expect(st.agents[0]?.socket).toBe('/tmp/a');
    });
  });

  it('cancellation is the only error', async () => {
    const { svc } = setup('linux', { SSH_AUTH_SOCK: '/s' }, (fs) => {
      fs.seed({ '/s': '' });
    });
    const ac = new AbortController();
    ac.abort();
    expect(codeOf(await svc.agentStatus({ signal: ac.signal }))).toBe('Cancelled');
  });

  it('cancelling a hanging ssh-add returns Cancelled', async () => {
    const { spawner, svc } = setup('linux', { SSH_AUTH_SOCK: '/s' }, (fs) => {
      fs.seed({ '/s': '' });
    });
    spawner.on(isAdd).hang();
    const ac = new AbortController();
    const p = svc.agentStatus({ signal: ac.signal });
    await new Promise((r) => setTimeout(r, 5));
    ac.abort();
    expect(codeOf(await p)).toBe('Cancelled');
  });

  it('never alters GIT_SSH_COMMAND in the ssh-add environment', async () => {
    const { spawner, svc } = setup(
      'linux',
      { SSH_AUTH_SOCK: '/s', GIT_SSH_COMMAND: 'ssh -v' },
      (fs) => {
        fs.seed({ '/s': '' });
      },
    );
    spawner.on(isAdd).stdout(SSH_ADD_OK);
    await svc.agentStatus();
    expect(spawner.calls[0]?.spec.env['GIT_SSH_COMMAND']).toBe('ssh -v');
    expect(spawner.calls[0]?.spec.env['SSH_AUTH_SOCK']).toBe('/s');
  });
});

describe('SshKeyService.list', () => {
  it('delegates to the ~/.ssh listing', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ [`${dir}/a.pub`]: `${ED} x\n` });
    const svc = new SshKeyService({ spawner: new FakeProcessSpawner(), env: new FakeEnv(), fs });
    const r = valueOf(await svc.list());
    expect(r.map((k) => k.name)).toEqual(['a']);
  });
});
