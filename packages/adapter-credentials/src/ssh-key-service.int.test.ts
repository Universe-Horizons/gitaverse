/**
 * SshKeyService against the real ssh-keygen, ssh-add and ssh-agent in a throwaway HOME.
 * Skipped when OpenSSH is missing.
 */
import { spawnSync } from 'node:child_process';
import { mkdtemp, readFile, rm, stat, mkdir, writeFile, readdir } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { describe, expect, it, onTestFinished } from 'vitest';

import { secret, type Result } from '@git-averse/kernel';
import { FakeEnv } from '@git-averse/testing';

import { NodeFs } from './__fixtures__/node-fs.js';
import { RealSpawner } from './__fixtures__/real-spawner.js';

import { SshKeyService } from './index.js';

const has = (tool: string, flag: string): boolean =>
  spawnSync(tool, [flag], { stdio: 'ignore' }).error === undefined;
const hasKeygen =
  process.platform !== 'win32' &&
  spawnSync('ssh-keygen', ['-?'], { stdio: 'ignore' }).error === undefined;
const hasAgent = hasKeygen && has('ssh-agent', '-?') && has('ssh-add', '-?');
const spawner = new RealSpawner();
const valueOf = <T>(r: Result<T>): T => {
  if (!r.ok)
    throw new Error(`expected Ok, got ${r.error.code}: ${JSON.stringify(r.error.details)}`);
  return r.value;
};
const codeOf = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);

async function home(vars: Record<string, string> = {}) {
  // A short path: agent sockets have a ~100 character limit.
  const base = await mkdtemp(join(tmpdir(), 'ssh-'));
  onTestFinished(async () => {
    await rm(base, { recursive: true, force: true });
  });
  const env = new FakeEnv({
    vars: { PATH: process.env['PATH'] ?? '/usr/bin:/bin', HOME: base, ...vars },
    homeDir: base,
    tmpDir: base,
  });
  return {
    base,
    env,
    ssh: join(base, '.ssh'),
    svc: new SshKeyService({ spawner, env, fs: new NodeFs() }),
  };
}

const fingerprintOfFile = (path: string): string => {
  const r = spawnSync('ssh-keygen', ['-l', '-E', 'sha256', '-f', path], { encoding: 'utf8' });
  return r.stdout.split(' ')[1] ?? '';
};

describe.skipIf(!hasKeygen)('SshKeyService with real ssh-keygen', () => {
  it('generates an ed25519 key pair that ssh-keygen accepts, and lists it', async () => {
    const { svc, ssh } = await home();
    const key = valueOf(await svc.generate({ name: 'work', comment: 'me@work' }));
    expect(key).toMatchObject({
      name: 'work',
      type: 'ssh-ed25519',
      comment: 'me@work',
      hasPrivateKey: true,
      encrypted: false,
    });
    expect(key.fingerprint).toBe(fingerprintOfFile(join(ssh, 'work.pub')));
    expect((await stat(join(ssh, 'work'))).mode & 0o777).toBe(0o600);
    expect(valueOf(await svc.list()).map((k) => k.name)).toEqual(['work']);
    expect(await readdir(ssh)).toEqual(expect.arrayContaining(['work', 'work.pub']));
    expect((await readdir(ssh)).filter((n) => n.includes('.new-'))).toEqual([]);
  });

  it('defaults the name and honours rsa bits and ecdsa curves', async () => {
    const { svc } = await home();
    const rsa = valueOf(await svc.generate({ type: 'rsa', bits: 2048 }));
    expect(rsa).toMatchObject({ name: 'id_rsa', type: 'ssh-rsa' });
    expect(
      spawnSync('ssh-keygen', ['-l', '-f', rsa.publicPath], { encoding: 'utf8' }).stdout,
    ).toMatch(/^2048 /);
    const ec = valueOf(await svc.generate({ type: 'ecdsa', bits: 384 }));
    expect(ec.type).toBe('ecdsa-sha2-nistp384');
  }, 60_000);

  it('a passphrase-protected key is really protected and the passphrase never appears in argv or files', async () => {
    const { svc, ssh } = await home();
    const pass = 'correct horse "battery" $staple `x` \\ #1';
    const key = valueOf(await svc.generate({ name: 'locked', passphrase: secret(pass) }));
    expect(key.encrypted).toBe(true);
    // Right passphrase unlocks it, an empty one does not.
    const good = spawnSync('ssh-keygen', ['-y', '-P', pass, '-f', join(ssh, 'locked')], {
      encoding: 'utf8',
    });
    expect(good.status).toBe(0);
    expect(good.stdout.split(' ')[1]?.trim()).toBe(key.key);
    expect(
      spawnSync('ssh-keygen', ['-y', '-P', '', '-f', join(ssh, 'locked')], { encoding: 'utf8' })
        .status,
    ).not.toBe(0);
    expect(await readFile(join(ssh, 'locked.pub'), 'utf8')).not.toContain('correct horse');
  });

  it('removes the temporary askpass helper after generating', async () => {
    const { svc, base } = await home();
    valueOf(await svc.generate({ name: 'k', passphrase: secret('12345 abc') }));
    expect((await readdir(base)).filter((n) => n.startsWith('git-averse-askpass'))).toEqual([]);
  });

  it('refuses to overwrite, then overwrites on request with a new key', async () => {
    const { svc } = await home();
    const first = valueOf(await svc.generate({ name: 'dup' }));
    expect(codeOf(await svc.generate({ name: 'dup' }))).toBe('WouldOverwrite');
    const second = valueOf(await svc.generate({ name: 'dup', overwrite: true }));
    expect(second.fingerprint).not.toBe(first.fingerprint);
    expect(valueOf(await svc.list())).toHaveLength(1);
  });

  it('unicode and spaces in name and comment', async () => {
    const { svc, ssh } = await home();
    const key = valueOf(
      await svc.generate({ name: 'clé 日本', comment: 'Álvaro Núñez <a@b.c> ; $(echo hi)' }),
    );
    expect(key.comment).toBe('Álvaro Núñez <a@b.c> ; $(echo hi)');
    expect(valueOf(await svc.list())[0]?.name).toBe('clé 日本');
    expect(await readdir(ssh)).toContain('clé 日本.pub');
  });

  it('lists keys it did not create, including protected legacy keys', async () => {
    const { svc, ssh } = await home();
    await mkdir(ssh, { recursive: true });
    spawnSync('ssh-keygen', [
      '-q',
      '-t',
      'rsa',
      '-b',
      '2048',
      '-m',
      'PEM',
      '-N',
      'legacy-pass',
      '-f',
      join(ssh, 'legacy'),
    ]);
    spawnSync('ssh-keygen', ['-q', '-t', 'ed25519', '-N', '', '-f', join(ssh, 'plain')]);
    await writeFile(join(ssh, 'known_hosts'), 'x');
    const keys = valueOf(await svc.list());
    expect(keys.map((k) => [k.name, k.encrypted])).toEqual([
      ['legacy', true],
      ['plain', false],
    ]);
    expect(keys[0]?.fingerprint).toBe(fingerprintOfFile(join(ssh, 'legacy.pub')));
  }, 60_000);

  it('cancelling generation leaves no half-made key behind', async () => {
    const { svc, ssh } = await home();
    const ac = new AbortController();
    const p = svc.generate({ type: 'rsa', bits: 16384, name: 'slow' }, { signal: ac.signal });
    setTimeout(() => {
      ac.abort();
    }, 50);
    expect(codeOf(await p)).toBe('Cancelled');
    expect((await readdir(ssh).catch(() => [])).filter((n) => n.includes('slow'))).toEqual([]);
  }, 60_000);

  it('a missing ssh-keygen is NotFound', async () => {
    const { env } = await home();
    const svc = new SshKeyService(
      { spawner, env, fs: new NodeFs() },
      { sshKeygen: 'no-such-keygen-xyz' },
    );
    expect(codeOf(await svc.generate({ name: 'k' }))).toBe('NotFound');
  });

  it('an unwritable ~/.ssh is reported as Io', async () => {
    const { svc, base } = await home();
    await writeFile(join(base, '.ssh'), 'a file, not a directory');
    expect(codeOf(await svc.generate({ name: 'k' }))).toBe('Io');
  });
});

describe.skipIf(!hasAgent)('SshKeyService.agentStatus with a real ssh-agent', () => {
  async function startAgent(base: string): Promise<string> {
    const sock = join(base, 'a.sock');
    const r = spawnSync('ssh-agent', ['-a', sock, '-s'], { encoding: 'utf8' });
    const pid = /SSH_AGENT_PID=(\d+)/.exec(r.stdout)?.[1];
    onTestFinished(() => {
      if (pid !== undefined) process.kill(Number(pid));
    });
    return sock;
  }

  it('sees an empty agent, then the identities that were added', async () => {
    const base = await mkdtemp(join(tmpdir(), 'ag-'));
    onTestFinished(async () => {
      await rm(base, { recursive: true, force: true });
    });
    const sock = await startAgent(base);
    const { svc, ssh } = await home({ SSH_AUTH_SOCK: sock });
    const empty = valueOf(await svc.agentStatus());
    expect(empty.available).toBe(true);
    expect(empty.agents[0]).toMatchObject({
      kind: 'ssh-agent',
      running: true,
      socket: sock,
      keys: [],
    });
    const key = valueOf(await svc.generate({ name: 'agentkey', comment: 'in agent' }));
    spawnSync('ssh-add', [join(ssh, 'agentkey')], { env: { ...process.env, SSH_AUTH_SOCK: sock } });
    const loaded = valueOf(await svc.agentStatus());
    expect(loaded.agents[0]?.keys).toEqual([
      { bits: 256, fingerprint: key.fingerprint, comment: 'in agent', type: 'ED25519' },
    ]);
  });

  it('a dead socket is reported as not running', async () => {
    const { svc } = await home({ SSH_AUTH_SOCK: '/nonexistent/agent.sock' });
    const st = valueOf(await svc.agentStatus());
    expect(st.available).toBe(false);
    expect(st.agents[0]).toMatchObject({ running: false });
  });

  it('a socket file with nobody listening is not running', async () => {
    const base = await mkdtemp(join(tmpdir(), 'ag-'));
    onTestFinished(async () => {
      await rm(base, { recursive: true, force: true });
    });
    const sock = join(base, 'a.sock');
    const started = spawnSync('ssh-agent', ['-a', sock, '-s'], { encoding: 'utf8' });
    const pid = /SSH_AGENT_PID=(\d+)/.exec(started.stdout)?.[1];
    // SIGKILL: the agent cannot clean up, so the socket file stays behind.
    process.kill(Number(pid), 'SIGKILL');
    await new Promise((r) => setTimeout(r, 100));
    expect((await stat(sock)).isSocket()).toBe(true);
    const { svc } = await home({ SSH_AUTH_SOCK: sock });
    expect(valueOf(await svc.agentStatus()).agents[0]?.running).toBe(false);
  });
});
