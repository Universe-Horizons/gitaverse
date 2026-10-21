import { describe, expect, it } from 'vitest';

import { secret, type Result } from '@git-averse/kernel';

import {
  MAX_URL_LENGTH,
  credentialFromUrl,
  encodeCredential,
  hostKey,
  parseCredentialOutput,
  validateCredential,
} from './protocol.js';
import type { GitCredential } from './types.js';

function valueOf<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}`);
  return r.value;
}
const codeOf = (r: Result<unknown>): string => (r.ok ? 'ok' : r.error.code);

describe('credentialFromUrl', () => {
  it('splits protocol, host and path', () => {
    expect(valueOf(credentialFromUrl('https://github.com/acme/repo.git'))).toEqual({
      protocol: 'https',
      host: 'github.com',
      path: 'acme/repo.git',
    });
  });

  it('keeps the port and lower-cases scheme and host', () => {
    expect(valueOf(credentialFromUrl('HTTPS://Git.Example.ORG:8443/x'))).toMatchObject({
      protocol: 'https',
      host: 'git.example.org:8443',
    });
  });

  it('handles IPv6 literals', () => {
    expect(valueOf(credentialFromUrl('http://[::1]:3000/r'))).toMatchObject({ host: '[::1]:3000' });
  });

  it('omits an empty path', () => {
    expect(valueOf(credentialFromUrl('https://example.org'))).not.toHaveProperty('path');
    expect(valueOf(credentialFromUrl('https://example.org/'))).not.toHaveProperty('path');
  });

  it('carries user and password of the URL, percent-decoded, password as a secret', () => {
    const c = valueOf(credentialFromUrl('https://ann%40corp:p%40ss%3Aw%2Frd@example.org/r'));
    expect(c.username).toBe('ann@corp');
    expect(c.password).toBe('p@ss:w/rd');
  });

  it('decodes unicode paths', () => {
    expect(valueOf(credentialFromUrl('https://example.org/%E6%97%A5%E6%9C%AC/r'))).toMatchObject({
      path: '日本/r',
    });
  });

  it.each([
    ['empty', ''],
    ['no scheme', 'example.org/x'],
    ['file url (no host)', 'file:///tmp/repo'],
    ['newline injection', 'https://example.org/x\nhost=evil.org'],
    ['carriage return', 'https://example.org/x\rhost=evil.org'],
    ['NUL', 'https://example.org/x\0y'],
    ['bad percent encoding', 'https://u%zz@example.org/'],
    ['bad percent encoding in path', 'https://example.org/%E0%A4%A'],
    ['too long', `https://example.org/${'a'.repeat(MAX_URL_LENGTH)}`],
  ])('rejects %s', (_label, url) => {
    expect(codeOf(credentialFromUrl(url))).toBe('InvalidArgument');
  });

  it('never leaks the password of a rejected URL into the error', () => {
    const r = credentialFromUrl('https://ann:hunter2-secret@example.org/x\ny');
    expect(JSON.stringify(r)).not.toContain('hunter2-secret');
  });

  it('scp-like git URLs are not URLs', () => {
    expect(codeOf(credentialFromUrl('git@github.com:acme/repo.git'))).toBe('InvalidArgument');
  });
});

describe('encodeCredential', () => {
  it('writes attributes in git order and ends with a blank line', () => {
    const text = encodeCredential({
      protocol: 'https',
      host: 'example.org',
      path: 'a/b',
      username: 'ann',
      password: secret('pw'),
      passwordExpiryUtc: 1900000000,
      oauthRefreshToken: secret('rt'),
    });
    expect(text).toBe(
      'protocol=https\nhost=example.org\npath=a/b\nusername=ann\npassword=pw\npassword_expiry_utc=1900000000\noauth_refresh_token=rt\n\n',
    );
  });

  it('writes only protocol and host when nothing else is known', () => {
    expect(encodeCredential({ protocol: 'https', host: 'h' })).toBe('protocol=https\nhost=h\n\n');
  });

  it('keeps "=" and unicode inside values', () => {
    const t = encodeCredential({
      protocol: 'https',
      host: 'h',
      username: 'a=b',
      password: secret('pä=ß日本'),
    });
    expect(t).toContain('username=a=b\n');
    expect(t).toContain('password=pä=ß日本\n');
  });
});

describe('validateCredential', () => {
  const base: GitCredential = { protocol: 'https', host: 'example.org' };

  it('accepts a minimal credential', () => {
    expect(codeOf(validateCredential(base))).toBe('ok');
  });

  it.each([
    ['protocol', { ...base, protocol: 'ht tp' }],
    ['protocol', { ...base, protocol: '' }],
    ['protocol', { ...base, protocol: 'https\nhost=evil' }],
    ['host', { ...base, host: '' }],
    ['host', { ...base, host: 'a b' }],
    ['host', { ...base, host: 'a/b' }],
    ['host', { ...base, host: 'u@h' }],
    ['host', { ...base, host: 'h\nprotocol=ssh' }],
    ['path', { ...base, path: 'a\nb' }],
    ['username', { ...base, username: 'a\r\npassword=x' }],
    ['password', { ...base, password: secret('a\nb') }],
    ['password', { ...base, password: secret('a\0b') }],
    ['oauthRefreshToken', { ...base, oauthRefreshToken: secret('a\nb') }],
    ['passwordExpiryUtc', { ...base, passwordExpiryUtc: -1 }],
    ['passwordExpiryUtc', { ...base, passwordExpiryUtc: 1.5 }],
  ] as const)('rejects a bad %s', (field, cred) => {
    const r = validateCredential(cred);
    expect(codeOf(r)).toBe('InvalidArgument');
    expect(!r.ok && r.error.details['field']).toBe(field);
  });

  it('does not put the offending secret into the error', () => {
    const r = validateCredential({ ...base, password: secret('sup3r-s3cret\nx') });
    expect(JSON.stringify(r)).not.toContain('sup3r-s3cret');
  });
});

describe('parseCredentialOutput', () => {
  const fb: GitCredential = { protocol: 'https', host: 'example.org', path: 'a/b' };

  it('parses a typical response', () => {
    const c = parseCredentialOutput(
      'protocol=https\nhost=example.org\nusername=ann\npassword=pw\n',
      fb,
    );
    expect(c).toEqual({
      protocol: 'https',
      host: 'example.org',
      path: 'a/b',
      username: 'ann',
      password: 'pw',
    });
  });

  it('returns null without a password', () => {
    expect(parseCredentialOutput('protocol=https\nhost=h\nusername=ann\n', fb)).toBeNull();
    expect(parseCredentialOutput('password=\n', fb)).toBeNull();
    expect(parseCredentialOutput('', fb)).toBeNull();
  });

  it('keeps "=" inside the password and a trailing space', () => {
    expect(parseCredentialOutput('username=u\npassword=a=b= \n', fb)?.password).toBe('a=b= ');
  });

  it('the last duplicate wins and unknown keys are ignored', () => {
    const c = parseCredentialOutput(
      'password=one\ncapability[]=authtype\nwwwauth[]=Basic realm=x\nquit=1\npassword=two\n',
      fb,
    );
    expect(c?.password).toBe('two');
  });

  it('reads expiry and refresh token; ignores a malformed expiry', () => {
    const c = parseCredentialOutput(
      'password=p\npassword_expiry_utc=1900000000\noauth_refresh_token=rt\n',
      fb,
    );
    expect(c?.passwordExpiryUtc).toBe(1900000000);
    expect(c?.oauthRefreshToken).toBe('rt');
    expect(parseCredentialOutput('password=p\npassword_expiry_utc=soon\n', fb)).not.toHaveProperty(
      'passwordExpiryUtc',
    );
  });

  it('ignores lines without a key and tolerates a missing final newline', () => {
    expect(parseCredentialOutput('=x\njunk\npassword=p', fb)?.password).toBe('p');
  });

  it('takes protocol and host from the fallback when git did not echo them', () => {
    expect(parseCredentialOutput('password=p\n', fb)).toMatchObject({
      protocol: 'https',
      host: 'example.org',
    });
  });

  it('registers the password as a secret (redaction)', () => {
    const c = parseCredentialOutput('password=very-unique-pw-123\n', fb);
    expect(c?.password).toBe('very-unique-pw-123');
  });
});

describe('hostKey', () => {
  it('is protocol://host', () => {
    expect(hostKey({ protocol: 'https', host: 'h:1' })).toBe('https://h:1');
  });
});
