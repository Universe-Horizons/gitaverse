import { describe, expect, it } from 'vitest';

import { PINNED_ENV_KEYS, assembleEnv, renderGlobalConfig } from './env.js';

const parent = {
  PATH: '/usr/bin',
  HOME: '/home/real',
  GIT_DIR: '/elsewhere',
  GIT_AUTHOR_NAME: 'Mallory',
  GIT_CONFIG_COUNT: '1',
  GIT_CONFIG_KEY_0: 'user.name',
  GIT_CONFIG_VALUE_0: 'Mallory',
  GIT_SSH_COMMAND: 'ssh -i key',
  GIT_EXEC_PATH: '/nonsense',
  SECRET_TOKEN: 'abc',
  TMPDIR: '/tmp',
  EDITOR: 'vim',
};

describe('assembleEnv', () => {
  const env = assembleEnv({ home: '/tmp/h', configPath: '/tmp/h/.gitconfig', parent });

  it('contains every pinned key', () => {
    for (const key of PINNED_ENV_KEYS) expect(env, key).toHaveProperty(key);
  });

  it('contains no inherited GIT_* variable', () => {
    for (const key of [
      'GIT_DIR',
      'GIT_AUTHOR_NAME',
      'GIT_CONFIG_COUNT',
      'GIT_CONFIG_KEY_0',
      'GIT_SSH_COMMAND',
      'GIT_EXEC_PATH',
    ]) {
      expect(env).not.toHaveProperty(key);
    }
    const allowed = new Set<string>(PINNED_ENV_KEYS);
    for (const key of Object.keys(env)) {
      if (key.startsWith('GIT_')) expect(allowed.has(key), key).toBe(true);
    }
  });

  it('drops unrelated parent variables but keeps PATH and TMPDIR', () => {
    expect(env).not.toHaveProperty('SECRET_TOKEN');
    expect(env).not.toHaveProperty('EDITOR');
    expect(env['PATH']).toBe('/usr/bin');
    expect(env['TMPDIR']).toBe('/tmp');
  });

  it('points HOME, XDG and the global config into the temporary directory', () => {
    expect(env['HOME']).toBe('/tmp/h');
    expect(env['USERPROFILE']).toBe('/tmp/h');
    expect(env['XDG_CONFIG_HOME']?.startsWith('/tmp/h')).toBe(true);
    expect(env['GIT_CONFIG_GLOBAL']).toBe('/tmp/h/.gitconfig');
    expect(env['GIT_CONFIG_NOSYSTEM']).toBe('1');
  });

  it('disables prompts, pagers and editors and pins locale and time zone', () => {
    expect(env['GIT_TERMINAL_PROMPT']).toBe('0');
    expect(env['GIT_EDITOR']).toBe('true');
    expect(env['GIT_PAGER']).toBe('cat');
    expect(env['LC_ALL']).toBe('C');
    expect(env['TZ']).toBe('UTC');
  });

  it('passes the Windows program-lookup variables through', () => {
    const w = assembleEnv({
      home: 'C:\\h',
      configPath: 'C:\\h\\.gitconfig',
      parent: {
        Path: 'C:\\Windows',
        SystemRoot: 'C:\\Windows',
        PATHEXT: '.EXE',
        ComSpec: 'cmd.exe',
      },
    });
    expect(w['Path']).toBe('C:\\Windows');
    expect(w['SystemRoot']).toBe('C:\\Windows');
    expect(w['PATHEXT']).toBe('.EXE');
    expect(w['ComSpec']).toBe('cmd.exe');
  });

  it('works with an empty parent environment', () => {
    const e = assembleEnv({ home: '/h', configPath: '/h/c', parent: {} });
    expect(e).not.toHaveProperty('PATH');
    expect(e['HOME']).toBe('/h');
  });

  it('every value is a string', () => {
    for (const v of Object.values(env)) expect(typeof v).toBe('string');
  });
});

describe('renderGlobalConfig', () => {
  it('pins identity, default branch and no signing', () => {
    const c = renderGlobalConfig({ autocrlf: false });
    expect(c).toContain('name = Fixture User');
    expect(c).toContain('defaultBranch = main');
    expect(c).toContain('gpgsign = false');
    expect(c).toContain('autocrlf = false');
  });

  it('renders autocrlf = true on request', () => {
    expect(renderGlobalConfig({ autocrlf: true })).toContain('autocrlf = true');
  });

  it('allows the file protocol for local submodules and ends with a newline', () => {
    const c = renderGlobalConfig({ autocrlf: false });
    expect(c).toContain('[protocol "file"]');
    expect(c.endsWith('\n')).toBe(true);
  });
});
