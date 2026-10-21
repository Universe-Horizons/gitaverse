import { assert, dictionary, property, string } from 'fast-check';
import { describe, expect, it } from 'vitest';

import { FakeEnv } from '@git-averse/testing';

import { buildPtyEnv, isAllowedInherited } from './pty-env.js';

const linux = (vars: Record<string, string>): FakeEnv => new FakeEnv({ platform: 'linux', vars });

describe('buildPtyEnv', () => {
  it('passes the allowlist and drops everything else (tokens, credentials)', () => {
    const r = buildPtyEnv(
      linux({
        PATH: '/usr/bin',
        HOME: '/home/a',
        LANG: 'en_US.UTF-8',
        LC_ALL: 'C',
        GITHUB_TOKEN: 'ghp_fake',
        AWS_SECRET_ACCESS_KEY: 'fake',
        SSH_AUTH_SOCK: '/tmp/agent',
        GPG_TTY: '/dev/pts/1',
        GIT_ASKPASS: '/x',
        TERM: 'dumb',
      }),
      undefined,
    );
    expect(r.ok && r.value).toEqual({
      PATH: '/usr/bin',
      HOME: '/home/a',
      LANG: 'en_US.UTF-8',
      LC_ALL: 'C',
      TERM: 'xterm-256color',
    });
  });

  it('adds extras on top and lets them override inherited values', () => {
    const r = buildPtyEnv(linux({ PATH: '/a' }), { PATH: '/b', FOO: 'bar', TERM: 'vt100' });
    expect(r.ok && r.value).toEqual({ PATH: '/b', FOO: 'bar', TERM: 'vt100' });
  });

  it('windows: names are case-insensitive; extras replace inherited spellings', () => {
    const e = new FakeEnv({
      platform: 'win32',
      vars: { Path: 'C:\\a', SystemRoot: 'C:\\Windows', Secret: 'x' },
    });
    const r = buildPtyEnv(e, { PATH: 'C:\\b' });
    expect(r.ok && r.value).toEqual({
      SystemRoot: 'C:\\Windows',
      TERM: 'xterm-256color',
      PATH: 'C:\\b',
    });
  });

  it.each([
    ['empty name', { '': 'x' }],
    ['equals in name', { 'A=B': 'x' }],
    ['NUL in name', { 'A\0': 'x' }],
    ['NUL in value', { A: 'x\0y' }],
  ])('rejects %s without echoing the value', (_n, extra) => {
    const r = buildPtyEnv(linux({}), extra);
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(JSON.stringify(r)).not.toContain('x\\u0000y');
  });

  it('property: no inherited variable outside the allowlist ever reaches the shell', () => {
    assert(
      property(
        dictionary(
          string({ minLength: 1, maxLength: 12 }).filter(
            (s) => !s.includes('=') && !s.includes('\0'),
          ),
          string({ maxLength: 20 }).filter((s) => !s.includes('\0')),
        ),
        (vars) => {
          const r = buildPtyEnv(linux(vars), undefined);
          if (!r.ok) return false;
          return Object.keys(r.value).every((k) => k === 'TERM' || isAllowedInherited(k, false));
        },
      ),
    );
  });

  it('LC_* prefix is allowed, lc_ lowercase is not on POSIX', () => {
    expect(isAllowedInherited('LC_TIME', false)).toBe(true);
    expect(isAllowedInherited('lc_time', false)).toBe(false);
    expect(isAllowedInherited('lc_time', true)).toBe(true);
  });

  it('POSIX names are case-sensitive: a lowercase spelling of an allowed name is dropped', () => {
    expect(isAllowedInherited('path', false)).toBe(false);
    expect(isAllowedInherited('Home', false)).toBe(false);
    expect(isAllowedInherited('Path', true)).toBe(true);
    const r = buildPtyEnv(linux({ PATH: '/bin', path: '/evil', SystemRoot: 'x' }), undefined);
    expect(r.ok && r.value).toEqual({ PATH: '/bin', TERM: 'xterm-256color' });
  });
});
