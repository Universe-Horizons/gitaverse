import { describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';
import { FakeEnv, InMemoryFileSystem } from '@git-averse/testing';

import { listSshPublicKeys, parsePubFile } from './ssh-keys.js';

const blob = 'AAAAC3NzaC1lZDI1NTE5AAAAIOnePieceOfTestKeyMaterial1111111111111111';
const pub = (c = 'me@host'): string => `ssh-ed25519 ${blob} ${c}\n`;

async function setup(opts: { windows?: boolean } = {}) {
  const env = new FakeEnv(opts.windows === true ? { platform: 'win32' } : {});
  const fs = new InMemoryFileSystem(opts.windows === true ? { windows: true } : {});
  const sep = opts.windows === true ? '\\' : '/';
  const dir = `${env.homeDir}${sep}.ssh`;
  await fs.mkdirp(dir);
  return { env, fs, dir, sep };
}

describe('parsePubFile', () => {
  it('takes the first key line, skipping comments and blanks', () => {
    expect(parsePubFile('/p/id.pub', 'id', `# hi\n\n${pub()}`)).toEqual({
      path: '/p/id.pub',
      name: 'id',
      type: 'ssh-ed25519',
      key: blob,
      comment: 'me@host',
      publicKey: `ssh-ed25519 ${blob} me@host`,
    });
  });
  it('has no comment suffix without a comment and rejects garbage', () => {
    expect(parsePubFile('p', 'n', `ssh-ed25519 ${blob}\r\n`)?.publicKey).toBe(
      `ssh-ed25519 ${blob}`,
    );
    expect(parsePubFile('p', 'n', 'garbage')).toBeUndefined();
    expect(parsePubFile('p', 'n', '')).toBeUndefined();
    expect(parsePubFile('p', 'n', '-----BEGIN OPENSSH PRIVATE KEY-----')).toBeUndefined();
  });
});

describe('listSshPublicKeys', () => {
  it('lists only .pub files, sorted, and ignores private keys, directories and junk', async () => {
    const { env, fs, dir } = await setup();
    await fs.writeFileAtomic(`${dir}/id_rsa.pub`, pub('rsa'));
    await fs.writeFileAtomic(`${dir}/id_ed25519.pub`, pub('ed'));
    await fs.writeFileAtomic(`${dir}/id_ed25519`, '-----BEGIN OPENSSH PRIVATE KEY-----\n');
    await fs.writeFileAtomic(`${dir}/known_hosts`, 'github.com ssh-ed25519 AAAA\n');
    await fs.writeFileAtomic(`${dir}/broken.pub`, 'not a key');
    await fs.writeFileAtomic(`${dir}/empty.pub`, '');
    await fs.mkdirp(`${dir}/folder.pub`);
    const r = await listSshPublicKeys(fs, env);
    expect(r.ok && r.value.map((k) => [k.name, k.comment])).toEqual([
      ['id_ed25519', 'ed'],
      ['id_rsa', 'rsa'],
    ]);
    expect(r.ok && r.value[0]?.path).toBe(`${dir}/id_ed25519.pub`);
  });

  it('answers an empty list when ~/.ssh does not exist', async () => {
    const env = new FakeEnv();
    expect(await listSshPublicKeys(new InMemoryFileSystem(), env)).toEqual({ ok: true, value: [] });
  });

  it('skips oversized files', async () => {
    const { env, fs, dir } = await setup();
    await fs.writeFileAtomic(`${dir}/huge.pub`, pub() + '#'.repeat(20_000));
    await fs.writeFileAtomic(`${dir}/ok.pub`, pub());
    const r = await listSshPublicKeys(fs, env);
    expect(r.ok && r.value.map((k) => k.name)).toEqual(['ok']);
  });

  it('works with Windows paths, spaces and unicode in the home directory', async () => {
    const env = new FakeEnv({ platform: 'win32', homeDir: 'C:\\Users\\Zoë Müller' });
    const fs = new InMemoryFileSystem({ windows: true });
    await fs.mkdirp('C:\\Users\\Zoë Müller\\.ssh');
    await fs.writeFileAtomic('C:\\Users\\Zoë Müller\\.ssh\\id_ed25519.pub', pub());
    const r = await listSshPublicKeys(fs, env);
    expect(r.ok && r.value[0]?.path).toBe('C:\\Users\\Zoë Müller\\.ssh\\id_ed25519.pub');
  });

  it('propagates directory errors other than NotFound', async () => {
    const { env, fs } = await setup();
    fs.failNext('readDir', 'Io');
    const r = await listSshPublicKeys(fs, env);
    expect(!r.ok && r.error.code).toBe('Io');
  });

  it('skips a file that cannot be read but stops on cancellation', async () => {
    const { env, fs, dir } = await setup();
    await fs.writeFileAtomic(`${dir}/a.pub`, pub('a'));
    await fs.writeFileAtomic(`${dir}/b.pub`, pub('b'));
    fs.failNext('readText', 'Io');
    const r = await listSshPublicKeys(fs, env);
    expect(r.ok && r.value.map((k) => k.name)).toEqual(['b']);
    const ac = new AbortController();
    ac.abort();
    const c = await listSshPublicKeys(fs, env, { signal: ac.signal });
    expect(!c.ok && c.error.code).toBe('Cancelled');
  });

  it('stops when a stat reports Cancelled', async () => {
    const { env, fs, dir } = await setup();
    await fs.writeFileAtomic(`${dir}/a.pub`, pub('a'));
    fs.failNext('stat', AppError.cancelled());
    const r = await listSshPublicKeys(fs, env);
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });
});
