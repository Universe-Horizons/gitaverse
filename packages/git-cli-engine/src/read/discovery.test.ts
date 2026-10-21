import { afterEach, describe, expect, it } from 'vitest';

import { errCode, fakeRepo, unitEngine, unwrap, type UnitEngine } from './__fixtures__/helpers.js';

const A = 'a'.repeat(40);
const S = '5'.repeat(64);

const facts = (
  o: {
    gitDir?: string;
    common?: string;
    bare?: boolean;
    format?: string;
    inside?: boolean;
    prefix?: string;
    head?: string;
  } = {},
): string =>
  [
    o.gitDir ?? '/repo/.git',
    o.common ?? '/repo/.git',
    String(o.bare ?? false),
    'false',
    o.format ?? 'sha1',
    String(o.inside ?? true),
    o.prefix ?? '',
    ...(o.head === undefined ? [] : [o.head]),
    '',
  ].join('\n');

const revParseArgs = [
  'rev-parse',
  '--path-format=absolute',
  '--absolute-git-dir',
  '--git-common-dir',
  '--is-bare-repository',
  '--is-shallow-repository',
  '--show-object-format',
  '--is-inside-work-tree',
  '--show-prefix',
  '--verify',
  '-q',
  '--end-of-options',
  'HEAD',
];

describe('DiscoveryCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  it('discovers from a subdirectory: rev-parse and symbolic-ref in that directory', async () => {
    u = unitEngine({ dirs: ['/repo/src/deep'] });
    u.spawner.on(['rev-parse']).stdout(facts({ prefix: 'src/deep/', head: A }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    const info = unwrap(await u.engine.discovery.discover('/repo/src/deep'));
    expect(info).toEqual({
      id: encodeURIComponent('/repo/.git'),
      worktree: '/repo',
      gitDir: '/repo/.git',
      commonDir: '/repo/.git',
      isBare: false,
      isShallow: false,
      objectFormat: 'sha1',
    });
    expect(u.args(0)).toEqual(revParseArgs);
    expect(u.args(1)).toEqual(['symbolic-ref', '-q', '--end-of-options', 'HEAD']);
    expect(u.spawner.calls.map((c) => c.spec.cwd)).toEqual(['/repo/src/deep', '/repo/src/deep']);
  });

  it('a file is discovered through its directory; Windows paths use Windows rules', async () => {
    u = unitEngine({ files: { '/repo/README.md': 'x' } });
    u.spawner.on(['rev-parse']).stdout(facts({ head: A }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    unwrap(await u.engine.discovery.discover('/repo/README.md'));
    expect(u.spawner.calls[0]?.spec.cwd).toBe('/repo');
    await u.engine.dispose();

    u = unitEngine({ windowsFs: true, files: { 'C:\\work\\repo\\file.txt': 'x' } });
    u.spawner
      .on(['rev-parse'])
      .stdout(facts({ gitDir: 'C:/work/repo/.git', common: 'C:/work/repo/.git', head: A }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    const info = unwrap(await u.engine.discovery.discover('C:\\work\\repo\\file.txt'));
    expect(u.spawner.calls[0]?.spec.cwd).toBe('C:\\work\\repo');
    expect(info.worktree).toBe('C:\\work\\repo');
    expect(errCode(await u.engine.discovery.discover('C:\\work\\missing'))).toBe('NotFound');
  });

  it('missing, relative and empty paths', async () => {
    u = unitEngine();
    expect(errCode(await u.engine.discovery.discover('/nope'))).toBe('NotFound');
    expect(errCode(await u.engine.discovery.discover('relative'))).toBe('InvalidArgument');
    expect(errCode(await u.engine.discovery.discover(''))).toBe('InvalidArgument');
    expect(errCode(await u.engine.discovery.discover('/a\0b'))).toBe('InvalidArgument');
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('outside a repository is NotARepository (classified from stderr)', async () => {
    u = unitEngine({ dirs: ['/tmp'] });
    u.spawner
      .on(['rev-parse'])
      .stderr('fatal: not a git repository (or any of the parent directories): .git\n')
      .exit(128);
    u.spawner
      .on(['symbolic-ref'])
      .stderr('fatal: not a git repository (or any of the parent directories): .git\n')
      .exit(128);
    expect(errCode(await u.engine.discovery.discover('/tmp'))).toBe('NotARepository');
  });

  it('head: branch, detached, unborn; bare repositories probe their git dir', async () => {
    u = unitEngine();
    u.spawner.on(['rev-parse']).stdout(facts({ head: A }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    u.spawner.on(['rev-parse']).stdout(facts({ head: A }));
    u.spawner.on(['symbolic-ref']).exit(1);
    u.spawner.on(['rev-parse']).stdout(facts()).exit(1);
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/trunk\n');
    expect(unwrap(await u.engine.discovery.head(fakeRepo()))).toEqual({
      kind: 'branch',
      ref: 'refs/heads/main',
      oid: A,
    });
    expect(unwrap(await u.engine.discovery.head(fakeRepo()))).toEqual({ kind: 'detached', oid: A });
    expect(unwrap(await u.engine.discovery.head(fakeRepo()))).toEqual({
      kind: 'unborn',
      ref: 'refs/heads/trunk',
    });
    u.spawner.on(['rev-parse']).stdout(
      facts({
        gitDir: '/repo.git',
        common: '/repo.git',
        bare: true,
        inside: false,
        format: 'sha256',
        head: S,
      }),
    );
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    expect(unwrap(await u.engine.discovery.head(fakeRepo({ bare: true })))).toEqual({
      kind: 'branch',
      ref: 'refs/heads/main',
      oid: S,
    });
    expect(u.spawner.calls.at(-1)?.spec.cwd).toBe('/repo.git');
  });

  it('inside the .git directory of a non-bare repository: redone from its worktree', async () => {
    u = unitEngine({ dirs: ['/repo/.git/refs'] });
    u.spawner.on(['rev-parse']).stdout(facts({ inside: false, head: A }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    u.spawner.on(['rev-parse']).stdout(facts({ head: A }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    const info = unwrap(await u.engine.discovery.discover('/repo/.git/refs'));
    expect(info.worktree).toBe('/repo');
    expect(u.spawner.calls.map((c) => c.spec.cwd)).toEqual([
      '/repo/.git/refs',
      '/repo/.git/refs',
      '/repo',
      '/repo',
    ]);
  });

  it('malformed rev-parse output is ParseError', async () => {
    u = unitEngine();
    u.spawner.on(['rev-parse']).stdout('only\ntwo\n');
    u.spawner.on(['symbolic-ref']).stdout('');
    expect(errCode(await u.engine.discovery.head(fakeRepo()))).toBe('ParseError');
  });

  it('operationState reads the state files (no process)', async () => {
    u = unitEngine({ files: { '/repo/.git/CHERRY_PICK_HEAD': `${A}\n` } });
    expect(unwrap(await u.engine.discovery.operationState(fakeRepo()))).toEqual({
      kind: 'cherryPick',
      head: A,
    });
    expect(u.spawner.calls).toHaveLength(0);
  });

  it('init: options to flags, then discovery of the new repository', async () => {
    u = unitEngine({ dirs: ['/new'] });
    u.spawner.on(['init']).exit(0);
    u.spawner
      .on(['rev-parse'])
      .stdout(facts({ gitDir: '/new/.git', common: '/new/.git', format: 'sha256' }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/trunk\n');
    const info = unwrap(
      await u.engine.discovery.init('/new', {
        bare: false,
        initialBranch: 'trunk',
        objectFormat: 'sha256',
      }),
    );
    expect(info.objectFormat).toBe('sha256');
    expect(u.args(0)).toEqual([
      'init',
      '--quiet',
      '--initial-branch=trunk',
      '--object-format=sha256',
      '--end-of-options',
      '/new',
    ]);
    expect(u.spawner.calls[0]?.spec.env['GIT_OPTIONAL_LOCKS']).toBeUndefined();
    u.spawner.on(['init']).exit(0);
    u.spawner
      .on(['rev-parse'])
      .stdout(facts({ gitDir: '/new.git', common: '/new.git', bare: true, inside: false }));
    u.spawner.on(['symbolic-ref']).stdout('refs/heads/main\n');
    u.fs.seedDir('/new.git');
    unwrap(await u.engine.discovery.init('/new.git', { bare: true }));
    expect(u.args(3)).toEqual(['init', '--quiet', '--bare', '--end-of-options', '/new.git']);
  });

  it('init refusals and failures', async () => {
    u = unitEngine();
    for (const branch of ['a..b', '-x', 'a b', 'x.lock', '']) {
      expect(errCode(await u.engine.discovery.init('/x', { initialBranch: branch }))).toBe(
        'InvalidArgument',
      );
    }
    expect(errCode(await u.engine.discovery.init('x', {}))).toBe('InvalidArgument');
    expect(u.spawner.calls).toHaveLength(0);
    u.spawner.on(['init']).stderr('fatal: cannot mkdir /root/x: Permission denied\n').exit(128);
    expect(errCode(await u.engine.discovery.init('/root/x', {}))).toBe('Io');
  });

  it('aborted signals are Cancelled before any work', async () => {
    u = unitEngine({ dirs: ['/repo'] });
    const ac = new AbortController();
    ac.abort();
    const o = { signal: ac.signal };
    expect(errCode(await u.engine.discovery.discover('/repo', o))).toBe('Cancelled');
    expect(errCode(await u.engine.discovery.head(fakeRepo(), o))).toBe('Cancelled');
    expect(errCode(await u.engine.discovery.operationState(fakeRepo(), o))).toBe('Cancelled');
    expect(errCode(await u.engine.discovery.init('/x', {}, o))).toBe('Cancelled');
    expect(u.spawner.calls).toHaveLength(0);
  });
});
