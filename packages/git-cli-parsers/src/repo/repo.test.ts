import { describe, expect, it } from 'vitest';

import {
  OID_A,
  OID_256,
  ZERO_OID,
  bytes,
  expectParseError,
  nulTerminated,
  unwrap,
  utf8,
} from '../__fixtures__/bytes.js';

import { ConfigListParser } from './config-list-parser.js';
import { RevParseParser } from './rev-parse-parser.js';
import { SubmoduleStatusParser } from './submodule-status-parser.js';
import { WorktreeListParser } from './worktree-list-parser.js';

describe('RevParseParser', () => {
  const p = new RevParseParser();
  const out = (o: {
    gitDir?: string;
    common?: string;
    bare?: string;
    shallow?: string;
    format?: string;
    inside?: string;
    prefix?: string;
    head?: string;
    eol?: string;
  }) => {
    const lines = [
      o.gitDir ?? '/r/.git',
      o.common ?? '/r/.git',
      o.bare ?? 'false',
      o.shallow ?? 'false',
      o.format ?? 'sha1',
      o.inside ?? 'true',
      o.prefix ?? '',
      ...(o.head === '' ? [] : [o.head ?? OID_A]),
    ];
    const eol = o.eol ?? '\n';
    return utf8(lines.join(eol) + eol);
  };
  const sym = (s: string) => utf8(s);

  it('exposes the exact commands', () => {
    expect(RevParseParser.args[0]).toBe('rev-parse');
    expect(RevParseParser.args).toContain('--path-format=absolute');
    expect(RevParseParser.args.slice(-3)).toEqual(['--verify', '-q', 'HEAD']);
    expect(RevParseParser.symbolicRefArgs).toEqual(['symbolic-ref', '-q', 'HEAD']);
  });

  it('parses a normal repository on a branch', () => {
    expect(unwrap(p.parseAll(out({}), '/r', sym('refs/heads/main\n')))).toEqual({
      id: '%2Fr%2F.git',
      worktree: '/r',
      gitDir: '/r/.git',
      commonDir: '/r/.git',
      isBare: false,
      isShallow: false,
      objectFormat: 'sha1',
      head: { kind: 'branch', ref: 'refs/heads/main', oid: OID_A },
    });
  });

  it('derives the worktree root from a subdirectory and the prefix', () => {
    expect(
      unwrap(p.parseAll(out({ prefix: 'src/deep/' }), '/r/src/deep', sym('refs/heads/main')))
        .worktree,
    ).toBe('/r');
    expect(
      unwrap(p.parseAll(out({ prefix: 'src/' }), '/r/src/', sym('refs/heads/main'))).worktree,
    ).toBe('/r');
    expect(unwrap(p.parseAll(out({ prefix: 'r/' }), '/r', sym('refs/heads/main'))).worktree).toBe(
      '/',
    );
    expect(unwrap(p.parseAll(out({}), '/', sym('refs/heads/main'))).worktree).toBe('/');
  });

  it('keeps native Windows separators of the given path', () => {
    const r = unwrap(
      p.parseAll(
        out({ gitDir: 'C:/r/.git', common: 'C:/r/.git', prefix: 'src/' }),
        'C:\\r\\src',
        sym('refs/heads/main'),
      ),
    );
    expect(r.worktree).toBe('C:\\r');
    expect(r.gitDir).toBe('C:/r/.git');
  });

  it('parses CRLF output', () => {
    expect(
      unwrap(p.parseAll(out({ eol: '\r\n' }), '/r', sym('refs/heads/main\r\n'))).head.kind,
    ).toBe('branch');
  });

  it('parses unborn, detached, bare, shallow and sha256 repositories', () => {
    expect(unwrap(p.parseAll(out({ head: '' }), '/r', sym('refs/heads/main'))).head).toEqual({
      kind: 'unborn',
      ref: 'refs/heads/main',
    });
    expect(unwrap(p.parseAll(out({}), '/r', sym(''))).head).toEqual({
      kind: 'detached',
      oid: OID_A,
    });
    const bare = unwrap(
      p.parseAll(
        out({ gitDir: '/b.git', common: '/b.git', bare: 'true', inside: 'false' }),
        '/b.git',
        sym('refs/heads/main'),
      ),
    );
    expect([bare.isBare, bare.worktree]).toEqual([true, null]);
    expect(
      unwrap(p.parseAll(out({ shallow: 'true' }), '/r', sym('refs/heads/main'))).isShallow,
    ).toBe(true);
    const s256 = unwrap(
      p.parseAll(out({ format: 'sha256', head: OID_256 }), '/r', sym('refs/heads/main')),
    );
    expect([s256.objectFormat, s256.head.oid]).toEqual(['sha256', OID_256]);
  });

  it('uses the common directory for the id of a linked worktree', () => {
    const r = unwrap(
      p.parseAll(
        out({ gitDir: '/r/.git/worktrees/wt', common: '/r/.git' }),
        '/wt',
        sym('refs/heads/feature'),
      ),
    );
    expect(r.id).toBe('%2Fr%2F.git');
    expect(r.gitDir).toBe('/r/.git/worktrees/wt');
  });

  it.each<[string, Uint8Array, string, string, RegExp]>([
    ['too few lines', utf8('/r/.git\n/r/.git\n'), '/r', 'refs/heads/main', /7 or 8 lines/],
    ['too many lines', utf8('x\n'.repeat(9)), '/r', 'refs/heads/main', /7 or 8 lines/],
    ['a relative git dir', out({ gitDir: '.git' }), '/r', 'refs/heads/main', /absolute path/],
    ['a relative common dir', out({ common: '.git' }), '/r', 'refs/heads/main', /absolute path/],
    ['a non-boolean', out({ bare: 'maybe' }), '/r', 'refs/heads/main', /true or false/],
    ['an unknown format', out({ format: 'md5' }), '/r', 'refs/heads/main', /object format/],
    [
      'a prefix that does not match the path',
      out({ prefix: 'other/' }),
      '/r/src',
      'refs/heads/main',
      /prefix/,
    ],
    ['a relative path', out({}), 'relative', 'refs/heads/main', /absolute path/],
    [
      'running outside the worktree',
      out({ inside: 'false' }),
      '/r/.git',
      'refs/heads/main',
      /inside the worktree/,
    ],
    ['a bad HEAD id', out({ head: 'zz' }), '/r', 'refs/heads/main', /object id/],
    ['a bad symbolic ref', out({}), '/r', 'refs/heads/a..b', /ref name/],
    ['no HEAD at all', out({ head: '' }), '/r', '', /neither a branch nor a commit/],
  ])('rejects %s', (_what, stdout, path, symbolic, reason) => {
    expectParseError(p.parseAll(stdout, path, utf8(symbolic)), reason);
  });
});

describe('ConfigListParser', () => {
  const p = new ConfigListParser();

  it('parses entries with scope, origin, multi-line values and value-less keys', () => {
    const input = nulTerminated(
      'global',
      'file:/home/u/.gitconfig',
      'user.name\nZoë',
      'local',
      'file:.git/config',
      'core.bare\nfalse',
      'local',
      'file:.git/config',
      'alias.multi\nline one\nline two',
      'command',
      'command line:',
      'section.flag',
      'worktree',
      'file:.git/config.worktree',
      'a.b\n',
      'system',
      'file:/etc/gitconfig',
      'x.y\nz',
    );
    expect(unwrap(p.parseAll(input))).toEqual([
      { key: 'user.name', value: 'Zoë', scope: 'global', origin: 'file:/home/u/.gitconfig' },
      { key: 'core.bare', value: 'false', scope: 'local', origin: 'file:.git/config' },
      {
        key: 'alias.multi',
        value: 'line one\nline two',
        scope: 'local',
        origin: 'file:.git/config',
      },
      { key: 'section.flag', value: '', scope: 'command', origin: 'command line:' },
      { key: 'a.b', value: '', scope: 'worktree', origin: 'file:.git/config.worktree' },
      { key: 'x.y', value: 'z', scope: 'system', origin: 'file:/etc/gitconfig' },
    ]);
  });

  it('returns nothing for empty output', () => {
    expect(unwrap(p.parseAll(new Uint8Array(0)))).toEqual([]);
  });

  it.each<[string, Uint8Array, RegExp]>([
    ['a missing final NUL', utf8('local\0file:x\0a.b\nc'), /end with NUL/],
    ['an incomplete entry', nulTerminated('local', 'file:x'), /incomplete/],
    ['an unknown scope', nulTerminated('unknown', 'blob:abc', 'a.b\nc'), /scope/],
    ['an empty key', nulTerminated('local', 'file:x', '\nvalue'), /empty config key/],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(p.parseAll(input), reason);
  });
});

describe('WorktreeListParser', () => {
  const p = new WorktreeListParser();
  const entry = (...attrs: readonly string[]) => bytes(nulTerminated(...attrs), [0]);

  it('returns nothing for empty output', () => {
    expect(unwrap(p.parseAll(new Uint8Array(0)))).toEqual([]);
  });

  it('parses main, linked, detached, locked, prunable and bare worktrees', () => {
    const input = bytes(
      entry('worktree /repo', `HEAD ${OID_A}`, 'branch refs/heads/main'),
      entry('worktree /wt/feature', `HEAD ${OID_A}`, 'branch refs/heads/feature', 'locked'),
      entry(
        'worktree /wt/with\nnewline',
        `HEAD ${OID_A}`,
        'detached',
        'locked on usb\nstick',
        'prunable gitdir file points to non-existent location',
      ),
      entry(
        'worktree /wt/unborn',
        `HEAD ${ZERO_OID}`,
        'branch refs/heads/new',
        'prunable',
        'future-attribute x',
      ),
    );
    expect(unwrap(p.parseAll(input))).toEqual([
      {
        path: '/repo',
        isBare: false,
        isDetached: false,
        isMain: true,
        head: OID_A,
        branch: 'refs/heads/main',
      },
      {
        path: '/wt/feature',
        isBare: false,
        isDetached: false,
        isMain: false,
        head: OID_A,
        branch: 'refs/heads/feature',
        locked: {},
      },
      {
        path: '/wt/with\nnewline',
        isBare: false,
        isDetached: true,
        isMain: false,
        head: OID_A,
        locked: { reason: 'on usb\nstick' },
        prunable: { reason: 'gitdir file points to non-existent location' },
      },
      {
        path: '/wt/unborn',
        isBare: false,
        isDetached: false,
        isMain: false,
        branch: 'refs/heads/new',
        prunable: {},
      },
    ]);
    expect(unwrap(p.parseAll(entry('worktree /srv/repo.git', 'bare')))).toEqual([
      { path: '/srv/repo.git', isBare: true, isDetached: false, isMain: true },
    ]);
  });

  it('accepts Windows paths', () => {
    expect(
      unwrap(p.parseAll(entry('worktree C:/Users/me/repo', `HEAD ${OID_A}`, 'detached')))[0]?.path,
    ).toBe('C:/Users/me/repo');
  });

  it.each<[string, Uint8Array, RegExp]>([
    ['a missing terminator', nulTerminated('worktree /repo'), /empty record terminator/],
    ['a single byte', utf8('\0'), /empty record terminator/],
    ['an empty entry', utf8('\0\0'), /empty worktree entry/],
    ['an entry without worktree', entry('HEAD x'), /start with "worktree"/],
    ['a worktree line without path', entry('worktree'), /start with "worktree"/],
    ['a relative path', entry('worktree repo'), /absolute path/],
    ['a bad HEAD', entry('worktree /r', 'HEAD zz'), /object id/],
    ['a bad branch', entry('worktree /r', 'branch a..b'), /ref name/],
  ])('rejects %s', (_what, input, reason) => {
    expectParseError(p.parseAll(input), reason);
  });
});

describe('SubmoduleStatusParser', () => {
  const p = new SubmoduleStatusParser();
  const modules = (...entries: readonly [string, string, string?][]) =>
    nulTerminated(
      ...entries.flatMap(([name, path, url]) => [
        `submodule.${name}.path\n${path}`,
        ...(url === undefined ? [] : [`submodule.${name}.url\n${url}`]),
      ]),
    );

  it('parses every state and joins names and URLs from .gitmodules', () => {
    const status = utf8(
      [
        ` ${OID_A} vendor/lib (v1.0-3-gabcdef)`,
        `+${OID_A} with space (heads/main)`,
        `-${OID_A} uninit`,
        `U${ZERO_OID} conflicted`,
        '',
      ].join('\n'),
    );
    const config = modules(
      ['lib', 'vendor/lib', 'https://example.com/lib.git'],
      ['space', 'with space'],
      ['un.dotted.name', 'uninit', 'u'],
      ['c', 'conflicted'],
      ['gone', 'missing/dir', 'g'],
    );
    expect(unwrap(p.parseAll(status, config))).toEqual([
      {
        name: 'lib',
        path: 'vendor/lib',
        url: 'https://example.com/lib.git',
        head: OID_A,
        state: 'initialized',
      },
      { name: 'space', path: 'with space', head: OID_A, state: 'modified' },
      { name: 'un.dotted.name', path: 'uninit', url: 'u', head: OID_A, state: 'uninitialized' },
      { name: 'c', path: 'conflicted', state: 'conflict' },
      { name: 'gone', path: 'missing/dir', url: 'g', state: 'missing' },
    ]);
  });

  it('disambiguates paths with parentheses using the declared paths', () => {
    const status = utf8(` ${OID_A} odd (name) (heads/main)\n -${OID_A} plain\n`.replace(' -', '-'));
    const r = unwrap(p.parseAll(status, modules(['odd', 'odd (name)'], ['plain', 'plain'])));
    expect(r.map((s) => s.path)).toEqual(['odd (name)', 'plain']);
  });

  it('falls back to stripping a trailing describe and to the path as name', () => {
    const r = unwrap(
      p.parseAll(
        utf8(` ${OID_A} undeclared (heads/main)\r\n ${OID_A} bare-path\n`),
        new Uint8Array(0),
      ),
    );
    expect(r).toEqual([
      { name: 'undeclared', path: 'undeclared', head: OID_A, state: 'initialized' },
      { name: 'bare-path', path: 'bare-path', head: OID_A, state: 'initialized' },
    ]);
  });

  it('decodes C-quoted paths and sha256 ids', () => {
    const r = unwrap(
      p.parseAll(utf8(` ${OID_256} "tab\\there" (x)\n`), modules(['t', 'tab\there'])),
    );
    expect(r).toEqual([{ name: 't', path: 'tab\there', head: OID_256, state: 'initialized' }]);
  });

  it('ignores unrelated .gitmodules keys and incomplete declarations', () => {
    const config = nulTerminated(
      'core.x\ny',
      'submodule.noperiod',
      'submodule.a.update\nnone',
      'submodule.b.url\nu',
    );
    expect(unwrap(p.parseAll(new Uint8Array(0), config))).toEqual([]);
  });

  it('does not report a declared path twice when it was normalised', () => {
    const r = unwrap(p.parseAll(utf8(` ${OID_A} lib\n`), modules(['library', 'lib/', 'u'])));
    expect(r).toEqual([
      { name: 'library', path: 'lib', url: 'u', head: OID_A, state: 'initialized' },
    ]);
  });

  it.each<[string, string, Uint8Array, RegExp]>([
    ['a malformed status line', 'garbage\n', new Uint8Array(0), /malformed status line/],
    ['a short id', ` ${'a'.repeat(39)} x\n`, new Uint8Array(0), /malformed status line/],
    ['an invalid path', ` ${OID_A} ../x\n`, new Uint8Array(0), /path/],
    ['an invalid declared path', '', utf8('submodule.x.path\n/abs\0'), /path/],
  ])('rejects %s', (_what, status, config, reason) => {
    expectParseError(p.parseAll(utf8(status), config), reason);
  });
});
