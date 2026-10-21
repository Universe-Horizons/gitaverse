import { afterEach, describe, expect, it } from 'vitest';

import { errCode, fakeRepo, unitEngine, unwrap, type UnitEngine } from './__fixtures__/helpers.js';

const entry = (scope: string, origin: string, key: string, value: string): string =>
  `${scope}\0${origin}\0${key}\n${value}\0`;

describe('ConfigCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  it('list(repo): one --list -z --show-scope --show-origin, without the command scope', async () => {
    u = unitEngine();
    u.spawner
      .on(['config', '--list'])
      .stdout(
        entry('global', 'file:/home/u/.gitconfig', 'user.name', 'Ann') +
          entry('local', 'file:.git/config', 'core.bare', 'false') +
          entry('command', 'command line:', 'core.quotepath', 'false'),
      );
    const list = unwrap(await u.engine.config.list(fakeRepo()));
    expect(list).toEqual([
      { scope: 'global', origin: 'file:/home/u/.gitconfig', key: 'user.name', value: 'Ann' },
      { scope: 'local', origin: 'file:.git/config', key: 'core.bare', value: 'false' },
    ]);
    expect(u.args(0)).toEqual(['config', '--list', '-z', '--show-scope', '--show-origin']);
    expect(u.spawner.calls[0]?.spec.cwd).toBe('/repo');
  });

  it('list(null): system and global separately; a missing file is an empty scope', async () => {
    u = unitEngine();
    u.spawner
      .on(['config', '--system'])
      .stderr("fatal: unable to read config file '/etc/gitconfig': No such file or directory\n")
      .exit(128);
    u.spawner
      .on(['config', '--global'])
      .stdout(entry('global', 'file:/h/.gitconfig', 'user.email', 'a@b'));
    const list = unwrap(await u.engine.config.list(null));
    expect(list.map((e) => e.key)).toEqual(['user.email']);
    expect(u.args(0)).toEqual([
      'config',
      '--system',
      '--list',
      '-z',
      '--show-scope',
      '--show-origin',
    ]);
    expect(u.args(1)).toEqual([
      'config',
      '--global',
      '--list',
      '-z',
      '--show-scope',
      '--show-origin',
    ]);
    expect(u.spawner.calls[0]?.spec.cwd).toBeUndefined();
  });

  it('list(null): other exit-128 failures are GitFailed; git errors propagate', async () => {
    u = unitEngine();
    u.spawner
      .on(['config', '--system'])
      .stderr(`${'x'.repeat(10_000)}\nfatal: bad config line 3 in file /etc/gitconfig\n`)
      .exit(128);
    const failed = await u.engine.config.list(null);
    expect(errCode(failed)).toBe('GitFailed');
    if (!failed.ok) {
      const tail = failed.error.details.stderrTail ?? '';
      expect(tail.length).toBeLessThanOrEqual(4096);
      expect(tail).toContain('bad config line 3');
    }
    u.spawner.on(['config', '--system']).stdout('');
    u.spawner.on(['config', '--global']).stderr('fatal: boom\n').exit(3);
    expect(errCode(await u.engine.config.list(null))).toBe('GitFailed');
    u.spawner.on(['config', '--list']).stdout('weird\0');
    expect(errCode(await u.engine.config.list(fakeRepo()))).toBe('ParseError');
  });

  it('get: the -z value (multi-line kept), null on exit 1', async () => {
    u = unitEngine();
    u.spawner.on(['config', '-z', '--get']).stdout('line one\nline two\0');
    expect(unwrap(await u.engine.config.get(fakeRepo(), 'alias.multi'))).toBe('line one\nline two');
    expect(u.args(0)).toEqual(['config', '-z', '--get', '--end-of-options', 'alias.multi']);
    u.spawner.on(['config', '-z', '--get']).exit(1);
    expect(unwrap(await u.engine.config.get(fakeRepo(), 'x.y'))).toBeNull();
  });

  it('set/unset per scope; values starting with "-" stay data; unsetting a missing key succeeds', async () => {
    u = unitEngine();
    u.spawner.on(['config', '--local']).exit(0);
    u.spawner.on(['config', '--global']).exit(0);
    u.spawner.on(['config', '--worktree', '--unset-all']).exit(5);
    unwrap(await u.engine.config.set(fakeRepo(), 'a.b', '-value', 'local'));
    unwrap(await u.engine.config.set(fakeRepo(), 'Section.Sub Section.key', 'v', 'global'));
    unwrap(await u.engine.config.unset(fakeRepo(), 'a.b', 'worktree'));
    expect(u.args(0)).toEqual(['config', '--local', '--end-of-options', 'a.b', '-value']);
    expect(u.args(1)).toEqual([
      'config',
      '--global',
      '--end-of-options',
      'Section.Sub Section.key',
      'v',
    ]);
    expect(u.args(2)).toEqual(['config', '--worktree', '--unset-all', '--end-of-options', 'a.b']);
    // Writes are not read-only commands.
    expect(u.spawner.calls[0]?.spec.env['GIT_OPTIONAL_LOCKS']).toBeUndefined();
  });

  it('a locked config file is Io; other failures propagate', async () => {
    u = unitEngine();
    u.spawner
      .on(['config', '--local'])
      .stderr('error: could not lock config file .git/config: File exists\n')
      .exit(255);
    expect(errCode(await u.engine.config.set(fakeRepo(), 'a.b', 'c', 'local'))).toBe('Io');
    u.spawner
      .on(['config', '--local'])
      .stderr('error: could not lock config file .git/config: File exists\n')
      .exit(255);
    expect(errCode(await u.engine.config.unset(fakeRepo(), 'a.b', 'local'))).toBe('Io');
    u.spawner.on(['config', '--local']).stderr('fatal: not in a git directory\n').exit(128);
    expect(errCode(await u.engine.config.set(fakeRepo(), 'a.b', 'c', 'local'))).not.toBe('Io');
  });

  it('invalid keys, scopes, values and credential keys are refused before spawning', async () => {
    u = unitEngine();
    for (const key of ['', 'a', '-a.b', 'a.b\n', 'a..', '.b', 'a.', 'a.1b', 'a b.c', 'a.b_c']) {
      expect(errCode(await u.engine.config.get(fakeRepo(), key))).toBe('InvalidArgument');
    }
    expect(errCode(await u.engine.config.set(fakeRepo(), 'a.b', 'v', 'system' as 'local'))).toBe(
      'InvalidArgument',
    );
    expect(errCode(await u.engine.config.set(fakeRepo(), 'a.b', 'nul\0', 'local'))).toBe(
      'InvalidArgument',
    );
    for (const key of [
      'remote.origin.password',
      'github.token',
      'x.clientSecret',
      'credential.https://h.helper',
      'credential.username',
    ]) {
      expect(errCode(await u.engine.config.set(fakeRepo(), key, 'v', 'local'))).toBe(
        'InvalidArgument',
      );
      expect(errCode(await u.engine.config.unset(fakeRepo(), key, 'local'))).toBe(
        'InvalidArgument',
      );
    }
    expect(
      errCode(
        await u.engine.config.set(
          fakeRepo(),
          'remote.origin.url',
          'https://user:pw@host/x',
          'local',
        ),
      ),
    ).toBe('InvalidArgument');
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('aborted signals are Cancelled', async () => {
    u = unitEngine();
    const ac = new AbortController();
    ac.abort();
    const o = { signal: ac.signal };
    expect(errCode(await u.engine.config.list(null, o))).toBe('Cancelled');
    expect(errCode(await u.engine.config.get(fakeRepo(), 'a.b', o))).toBe('Cancelled');
    expect(errCode(await u.engine.config.set(fakeRepo(), 'a.b', 'c', 'local', o))).toBe(
      'Cancelled',
    );
    expect(errCode(await u.engine.config.unset(fakeRepo(), 'a.b', 'local', o))).toBe('Cancelled');
  });
});
