import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { FakeEnv, InMemoryFileSystem } from '@git-averse/testing';

import {
  fingerprintOf,
  isPrivateKeyEncrypted,
  joinNative,
  listSshKeys,
  parsePubFile,
} from './ssh-keys.js';

// Public keys generated with ssh-keygen; fingerprints as printed by `ssh-keygen -l -E sha256`.
const ED = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGv7sa9zHp6ERWjNzQutNUKYCsqr8eJRePRccirihRot';
const ED_FPR = 'SHA256:erzVgcSEG42x5lyXezxGIfDE6iOTAxWFN0Y+d8kGx6c';
const ECDSA =
  'ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBNyv3znHEww+hchpjJGQ2BPLElu9q8Shg9x5Dx+eAf3DBoKo42xogqXZSiXxisGxkT92mt6nDfXu7U5Tc3pr+F8=';
const ECDSA_FPR = 'SHA256:dlq/uh2QU6VUx99/aywKIwAjRcgb+8W2csj+NgVgQ60';

/** An OpenSSH private key file with only the header the detector looks at. */
function opensshPrivate(cipher: string): string {
  const str = (s: string): Buffer => {
    const b = Buffer.alloc(4 + s.length);
    b.writeUInt32BE(s.length, 0);
    b.write(s, 4, 'latin1');
    return b;
  };
  const body = Buffer.concat([
    Buffer.from('openssh-key-v1\0', 'latin1'),
    str(cipher),
    str('none'),
    str(''),
  ]);
  const b64 = body.toString('base64').replace(/(.{70})/g, '$1\n');
  return `-----BEGIN OPENSSH PRIVATE KEY-----\n${b64}\n-----END OPENSSH PRIVATE KEY-----\n`;
}

describe('fingerprintOf', () => {
  it('matches ssh-keygen for ed25519 and ecdsa', () => {
    expect(fingerprintOf(ED.split(' ')[1] ?? '')).toBe(ED_FPR);
    expect(fingerprintOf(ECDSA.split(' ')[1] ?? '')).toBe(ECDSA_FPR);
  });

  it('refuses non-base64', () => {
    expect(fingerprintOf('')).toBeUndefined();
    expect(fingerprintOf('not base64!')).toBeUndefined();
    expect(fingerprintOf('abc$')).toBeUndefined();
  });
});

describe('parsePubFile', () => {
  it('parses type, key and comment (spaces in the comment kept)', () => {
    expect(parsePubFile(`${ED} golden key @ laptop\n`)).toEqual({
      type: 'ssh-ed25519',
      key: ED.split(' ')[1],
      comment: 'golden key @ laptop',
    });
  });

  it('accepts a key without comment, CRLF, BOM, blank and # lines', () => {
    expect(parsePubFile(`\uFEFF\r\n# note\r\n\r\n${ED}\r\n`)).toMatchObject({
      type: 'ssh-ed25519',
      comment: '',
    });
  });

  it('uses only the first key line', () => {
    expect(parsePubFile(`${ED} one\n${ECDSA} two\n`)?.comment).toBe('one');
  });

  it.each([
    ['empty', ''],
    ['only comments', '# a\n# b\n'],
    ['one token', 'ssh-ed25519'],
    ['unknown type', 'foo AAAA'],
    ['options prefix (authorized_keys line)', `command="x" ${ED}`],
    ['bad base64', 'ssh-ed25519 !!!!'],
    ['private key', '-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n'],
  ])('rejects %s', (_l, text) => {
    expect(parsePubFile(text)).toBeUndefined();
  });

  it('never throws on arbitrary text', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 300 }), (t) => void parsePubFile(t)),
      { numRuns: 300 },
    );
  });
});

describe('isPrivateKeyEncrypted', () => {
  it('reads the cipher of an OpenSSH key', () => {
    expect(isPrivateKeyEncrypted(opensshPrivate('none'))).toBe(false);
    expect(isPrivateKeyEncrypted(opensshPrivate('aes256-ctr'))).toBe(true);
    expect(isPrivateKeyEncrypted(opensshPrivate('chacha20-poly1305@openssh.com'))).toBe(true);
  });

  it('knows PEM and PKCS#8', () => {
    expect(
      isPrivateKeyEncrypted(
        '-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\nabc\n-----END RSA PRIVATE KEY-----',
      ),
    ).toBe(true);
    expect(
      isPrivateKeyEncrypted('-----BEGIN RSA PRIVATE KEY-----\nMIIE\n-----END RSA PRIVATE KEY-----'),
    ).toBe(false);
    expect(
      isPrivateKeyEncrypted('-----BEGIN EC PRIVATE KEY-----\nMHc\n-----END EC PRIVATE KEY-----'),
    ).toBe(false);
    expect(
      isPrivateKeyEncrypted(
        '-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIF\n-----END ENCRYPTED PRIVATE KEY-----',
      ),
    ).toBe(true);
    expect(
      isPrivateKeyEncrypted('-----BEGIN PRIVATE KEY-----\nMIIF\n-----END PRIVATE KEY-----'),
    ).toBe(false);
  });

  it('is null for what it does not understand', () => {
    expect(
      isPrivateKeyEncrypted('PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: none\n'),
    ).toBeNull();
    expect(isPrivateKeyEncrypted('')).toBeNull();
    expect(
      isPrivateKeyEncrypted(
        '-----BEGIN OPENSSH PRIVATE KEY-----\n!!!!\n-----END OPENSSH PRIVATE KEY-----',
      ),
    ).toBeNull();
    const huge = Buffer.concat([
      Buffer.from('openssh-key-v1\0', 'latin1'),
      Buffer.from([0xff, 0xff, 0xff, 0xff]),
    ]);
    expect(
      isPrivateKeyEncrypted(
        `-----BEGIN OPENSSH PRIVATE KEY-----\n${huge.toString('base64')}\n-----END OPENSSH PRIVATE KEY-----`,
      ),
    ).toBeNull();
  });

  it('never throws on arbitrary text', () => {
    fc.assert(
      fc.property(fc.string({ maxLength: 300 }), (t) => void isPrivateKeyEncrypted(t)),
      { numRuns: 300 },
    );
  });
});

describe('joinNative', () => {
  it('joins with the platform separator without doubling', () => {
    expect(joinNative('linux', '/home/a/', '.ssh', 'id')).toBe('/home/a/.ssh/id');
    expect(joinNative('win32', 'C:\\Users\\a\\', '.ssh', 'id')).toBe('C:\\Users\\a\\.ssh\\id');
    expect(joinNative('linux', '/', 'x')).toBe('/x');
  });
});

describe('listSshKeys', () => {
  const env = new FakeEnv();
  const dir = '/home/test/.ssh';

  it('is empty when ~/.ssh does not exist', async () => {
    expect(await listSshKeys(new InMemoryFileSystem(), env)).toEqual({ ok: true, value: [] });
  });

  it('lists key pairs sorted by name with fingerprint, private key presence and protection', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({
      [`${dir}/id_ed25519.pub`]: `${ED} golden@example\n`,
      [`${dir}/id_ed25519`]: opensshPrivate('aes256-ctr'),
      [`${dir}/a_ecdsa.pub`]: `${ECDSA}\n`,
      [`${dir}/a_ecdsa`]: opensshPrivate('none'),
      [`${dir}/lonely.pub`]: `${ED} lonely\n`,
    });
    const r = await listSshKeys(fs, env);
    expect(
      r.ok && r.value.map((k) => [k.name, k.fingerprint, k.hasPrivateKey, k.encrypted]),
    ).toEqual([
      ['a_ecdsa', ECDSA_FPR, true, false],
      ['id_ed25519', ED_FPR, true, true],
      ['lonely', ED_FPR, false, null],
    ]);
    const first = r.ok ? r.value[1] : undefined;
    expect(first).toMatchObject({
      path: `${dir}/id_ed25519`,
      publicPath: `${dir}/id_ed25519.pub`,
      type: 'ssh-ed25519',
      comment: 'golden@example',
      publicKey: `${ED} golden@example`,
    });
  });

  it('skips malformed, oversized and non-pub files, directories named *.pub', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({
      [`${dir}/bad.pub`]: 'garbage\n',
      [`${dir}/huge.pub`]: `${ED} ${'x'.repeat(20000)}\n`,
      [`${dir}/ok.pub`]: `${ED}\n`,
      [`${dir}/known_hosts`]: 'x',
      [`${dir}/config`]: 'Host *\n',
      [`${dir}/.pub`]: `${ED}\n`,
    });
    fs.seedDir(`${dir}/dir.pub`);
    const r = await listSshKeys(fs, env);
    expect(r.ok && r.value.map((k) => k.name)).toEqual(['ok']);
  });

  it('handles CRLF .pub files and unicode names and comments', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ [`${dir}/clé 日本.pub`]: `${ED} Álvaro@ünï\r\n` });
    const r = await listSshKeys(fs, env);
    expect(r.ok && r.value[0]).toMatchObject({ name: 'clé 日本', comment: 'Álvaro@ünï' });
  });

  it('does not inspect an oversized private key', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ [`${dir}/k.pub`]: `${ED}\n`, [`${dir}/k`]: 'x'.repeat(300 * 1024) });
    const r = await listSshKeys(fs, env);
    expect(r.ok && r.value[0]).toMatchObject({ hasPrivateKey: true, encrypted: null });
  });

  it('follows a symlinked .pub', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ '/elsewhere/real.pub': `${ED}\n` });
    fs.seedDir(dir);
    fs.symlink(`${dir}/link.pub`, '/elsewhere/real.pub');
    const r = await listSshKeys(fs, env);
    expect(r.ok && r.value.map((k) => k.name)).toEqual(['link']);
  });

  it('works with Windows paths', async () => {
    const wenv = new FakeEnv({ platform: 'win32' });
    const fs = new InMemoryFileSystem({ windows: true });
    fs.seed({ 'C:\\Users\\test\\.ssh\\id_ed25519.pub': `${ED} w\n` });
    const r = await listSshKeys(fs, wenv);
    expect(r.ok && r.value[0]?.publicPath).toBe('C:\\Users\\test\\.ssh\\id_ed25519.pub');
  });

  it('propagates a listing failure other than NotFound, and cancellation', async () => {
    const fs = new InMemoryFileSystem();
    fs.failNext('readDir', 'Io');
    const r = await listSshKeys(fs, env);
    expect(!r.ok && r.error.code).toBe('Io');
    const ac = new AbortController();
    ac.abort();
    const fs2 = new InMemoryFileSystem();
    fs2.seed({ [`${dir}/a.pub`]: `${ED}\n` });
    const c = await listSshKeys(fs2, env, { signal: ac.signal });
    expect(!c.ok && c.error.code).toBe('Cancelled');
  });

  it('skips a key whose file cannot be read but lists the others', async () => {
    const fs = new InMemoryFileSystem();
    fs.seed({ [`${dir}/a.pub`]: `${ED}\n`, [`${dir}/b.pub`]: `${ECDSA}\n` });
    fs.failNext('readText', 'Io');
    const r = await listSshKeys(fs, env);
    expect(r.ok && r.value.map((k) => k.name)).toEqual(['b']);
  });
});
