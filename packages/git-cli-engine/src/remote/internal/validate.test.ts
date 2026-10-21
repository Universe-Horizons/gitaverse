import { describe, expect, it } from 'vitest';

import { REDACTED, secret } from '@git-averse/kernel';

import {
  checkAskpassEnv,
  checkBranchName,
  checkPositiveInt,
  checkRefspec,
  checkRemoteName,
  checkRemoteOrUrl,
  checkRemoteRef,
  checkSparsePaths,
  checkUrl,
  displayUrl,
  maxArgLength,
  proxyEnv,
} from './validate.js';

const okOf = (r: { ok: boolean }): boolean => r.ok;

describe('checkRemoteName', () => {
  it('accepts git remote names, including dots, slashes and unicode', () => {
    for (const n of ['origin', 'up-stream', 'my.fork', 'team/fork', 'ünï']) {
      expect(okOf(checkRemoteName(n)), n).toBe(true);
    }
  });

  it('refuses empty, dash, whitespace, control characters and invalid ref syntax', () => {
    for (const n of [
      '',
      '-x',
      'a b',
      'a\tb',
      'a\nb',
      'a..b',
      'a:b',
      'a~1',
      'a^',
      'x.lock/y',
      '/x',
      'x/',
      'a@{1}',
      'x'.repeat(maxArgLength + 1),
    ]) {
      const r = checkRemoteName(n);
      expect(r.ok, JSON.stringify(n)).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    }
    expect(checkRemoteName(42).ok).toBe(false);
  });
});

describe('checkUrl', () => {
  it('accepts transports git supports and local paths', () => {
    for (const u of [
      'https://example.com/team/repo.git',
      'http://127.0.0.1:8080/r.git',
      'ssh://example.com:2222/repo.git',
      'git@example.com:team/repo.git',
      'git://127.0.0.1:9418/r.git',
      'file:///tmp/r.git',
      '/tmp/r.git',
      '../r.git',
      'C:\\repos\\r.git',
      'https://example.com/ünïcødé.git',
    ]) {
      expect(okOf(checkUrl(u)), u).toBe(true);
    }
  });

  it('refuses program-running transports, dashes, control characters and spaces in front', () => {
    for (const u of [
      'ext::sh -c touch% /tmp/pwned',
      'EXT::x',
      'fd::17',
      '-oProxyCommand=x',
      ' https://x',
      'https://x\n',
      'a\u0000b',
      '',
    ]) {
      const r = checkUrl(u);
      expect(r.ok, JSON.stringify(u)).toBe(false);
    }
  });

  it('refuses userinfo (credentials or a user name) with a reason', () => {
    for (const u of [
      'https://user:pass@example.com/r.git',
      'https://user@example.com/r.git',
      'ssh://git:pw@example.com/r.git',
      'ssh://@example.com/r.git',
      'sshx://git@example.com/r.git',
    ]) {
      const r = checkUrl(u);
      expect(r.ok).toBe(false);
      if (!r.ok) {
        expect(r.error.details['reason']).toBe('urlUserinfo');
        expect(JSON.stringify(r.error)).not.toContain('pass');
      }
    }
  });

  it('accepts a bare SSH login name (custom ports need the ssh:// form)', () => {
    for (const u of [
      'ssh://git@example.com/r.git',
      'ssh://git@example.com:7999/p/r.git',
      'git+ssh://git@example.com/r.git',
      'SSH+GIT://git@example.com/r.git',
    ]) {
      expect(checkUrl(u)).toEqual({ ok: true, value: u });
    }
  });

  it('refuses credential query parameters and registered secrets', () => {
    const r = checkUrl('https://example.com/r.git?access_token=abc');
    expect(!r.ok && r.error.details['reason']).toBe('urlSecret');
    const s = secret('fake-secret-in-url-0123456789');
    expect(checkUrl(`https://example.com/${s}/r.git`).ok).toBe(false);
  });
});

describe('checkRemoteOrUrl', () => {
  it('treats plain names as remotes and anything with : / \\ as a URL', () => {
    expect(checkRemoteOrUrl('origin')).toEqual({ ok: true, value: 'origin' });
    expect(checkRemoteOrUrl('/tmp/r.git').ok).toBe(true);
    expect(checkRemoteOrUrl('team/fork').ok).toBe(true);
    expect(checkRemoteOrUrl('ext::sh').ok).toBe(false);
    expect(checkRemoteOrUrl('-x').ok).toBe(false);
  });
});

describe('displayUrl', () => {
  it('hides passwords but keeps user names', () => {
    expect(displayUrl('https://user:pa55@example.com/r.git')).toEqual({
      url: `https://user:${REDACTED}@example.com/r.git`,
      credentials: true,
    });
    expect(displayUrl('ssh://git@example.com/r.git')).toEqual({
      url: 'ssh://git@example.com/r.git',
      credentials: true,
    });
    expect(displayUrl('git@example.com:r.git')).toEqual({
      url: 'git@example.com:r.git',
      credentials: false,
    });
    expect(displayUrl('https://example.com/r.git?token=abc')).toEqual({
      url: `https://example.com/r.git?token=${REDACTED}`,
      credentials: true,
    });
    expect(displayUrl('https://u:p@h/x?token=abc').url).toBe(
      `https://u:${REDACTED}@h/x?token=${REDACTED}`,
    );
  });
});

describe('checkRefspec', () => {
  it('accepts fetch and push refspecs', () => {
    for (const s of [
      'main',
      'HEAD',
      'HEAD:refs/heads/topic',
      '+refs/heads/*:refs/remotes/origin/*',
      'refs/tags/v1:refs/tags/v1',
      ':refs/heads/gone',
      '^refs/heads/skip*',
      'a'.repeat(40),
      'abc1234:refs/heads/x',
      'feature/ünï',
      'refs/heads/main:',
    ]) {
      expect(okOf(checkRefspec(s)), s).toBe(true);
    }
  });

  it('refuses malformed refspecs', () => {
    for (const s of [
      '',
      ':',
      '-x',
      '+-x',
      'a b',
      'a:b:c',
      'refs/heads/*:refs/remotes/x',
      'a..b',
      '^a:b',
      'a\nb',
      '+',
    ]) {
      expect(checkRefspec(s).ok, JSON.stringify(s)).toBe(false);
    }
  });
});

describe('checkRemoteRef / checkBranchName / checkPositiveInt', () => {
  it('validates remote refs, optionally with patterns', () => {
    expect(checkRemoteRef('refs/heads/main').ok).toBe(true);
    expect(checkRemoteRef('main').ok).toBe(true);
    expect(checkRemoteRef('feat*').ok).toBe(false);
    expect(checkRemoteRef('feat*', true).ok).toBe(true);
    expect(checkRemoteRef('a:b').ok).toBe(false);
    expect(checkRemoteRef('-a').ok).toBe(false);
  });

  it('validates branch names', () => {
    expect(checkBranchName('release/1.0').ok).toBe(true);
    expect(checkBranchName('v1.0').ok).toBe(true);
    expect(checkBranchName('a b').ok).toBe(false);
    expect(checkBranchName('a..b').ok).toBe(false);
    expect(checkBranchName('-b').ok).toBe(false);
  });

  it('accepts positive safe integers only', () => {
    expect(checkPositiveInt(1, 'depth')).toEqual({ ok: true, value: 1 });
    for (const v of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 2 ** 60, '3']) {
      expect(checkPositiveInt(v, 'depth').ok, String(v)).toBe(false);
    }
  });
});

describe('checkSparsePaths', () => {
  it('normalises slashes and accepts unicode directories', () => {
    expect(checkSparsePaths(['/src/', 'docs', 'ünï/x'])).toEqual({
      ok: true,
      value: ['src', 'docs', 'ünï/x'],
    });
  });

  it('refuses empty lists, traversal, newlines, dashes and non-strings', () => {
    for (const list of [[], ['../x'], ['a/../b'], ['a\nb'], ['-x'], [''], ['/'], [3]]) {
      expect(checkSparsePaths(list).ok, JSON.stringify(list)).toBe(false);
    }
  });
});

describe('checkAskpassEnv / proxyEnv', () => {
  it('allows only askpass variables', () => {
    expect(
      checkAskpassEnv({
        GIT_ASKPASS: '/x',
        SSH_ASKPASS: '/x',
        SSH_ASKPASS_REQUIRE: 'force',
        GIT_AVERSE_ASKPASS_SOCKET: '/s',
        GIT_AVERSE_ASKPASS_TOKEN: 'ab',
      }).ok,
    ).toBe(true);
    for (const env of [{ GIT_SSH_COMMAND: 'evil' }, { GIT_ASKPASS: 'a\0b' }, { PATH: '/tmp' }]) {
      const r = checkAskpassEnv(env);
      expect(!r.ok && r.error.code).toBe('InvalidArgument');
    }
  });

  it('maps proxy settings to environment variables', () => {
    expect(
      proxyEnv({
        url: 'http://proxy.local:3128',
        noProxy: 'localhost,.corp',
        caInfo: '/etc/ca.pem',
      }),
    ).toEqual({
      ok: true,
      value: {
        http_proxy: 'http://proxy.local:3128',
        https_proxy: 'http://proxy.local:3128',
        no_proxy: 'localhost,.corp',
        GIT_SSL_CAINFO: '/etc/ca.pem',
      },
    });
    expect(proxyEnv({})).toEqual({ ok: true, value: {} });
    expect(proxyEnv({ url: 'socks5h://127.0.0.1:1080' }).ok).toBe(true);
  });

  it('refuses proxy credentials and malformed values', () => {
    for (const p of [
      { url: 'http://user:pw@proxy:3128' },
      { url: 'http://user@proxy:3128' },
      { url: 'ftp://proxy' },
      { url: 'http://proxy/path' },
      { url: '-x' },
      { noProxy: 'a\nb' },
      { caInfo: '' },
    ]) {
      expect(proxyEnv(p).ok, JSON.stringify(p)).toBe(false);
    }
  });
});
