import { describe, expect, it } from 'vitest';

import { OID_A, OID_B, OID_C, expectErr, fakeStack, unwrap } from './__fixtures__/fake-stack.js';
import { lfsPatterns } from './lfs.js';
import { parseLsRemote } from './ls-remote.js';

const enc = new TextEncoder();

describe('parseLsRemote', () => {
  it('parses refs, symrefs and peeled tags (CRLF tolerated)', () => {
    const out = [
      `ref: refs/heads/main\tHEAD`,
      `${OID_A}\tHEAD`,
      `${OID_A}\trefs/heads/main`,
      `${OID_B}\trefs/tags/v1\r`,
      `${OID_C}\trefs/tags/v1^{}`,
      `${OID_B}\trefs/heads/ünï`,
      '',
    ].join('\n');
    expect(parseLsRemote(enc.encode(out))).toEqual({
      ok: true,
      value: {
        head: 'refs/heads/main',
        refs: [
          { name: 'HEAD', oid: OID_A, symref: 'refs/heads/main' },
          { name: 'refs/heads/main', oid: OID_A },
          { name: 'refs/tags/v1', oid: OID_B, peeled: OID_C },
          { name: 'refs/heads/ünï', oid: OID_B },
        ],
      },
    });
  });

  it('empty output: no refs, no head', () => {
    expect(parseLsRemote(new Uint8Array())).toEqual({ ok: true, value: { refs: [], head: null } });
  });

  it('malformed lines are ParseError', () => {
    for (const bad of [
      'no-tab',
      `${OID_A}\t`,
      '\tname',
      `zz\trefs/heads/x`,
      `${OID_A}\trefs/tags/x^{}`,
    ]) {
      const r = parseLsRemote(enc.encode(`${bad}\n`));
      expect(!r.ok && r.error.code, bad).toBe('ParseError');
    }
  });
});

describe('lsRemote', () => {
  it('argv for a remote name with heads, tags and patterns', async () => {
    const s = fakeStack();
    s.spawner.on(['ls-remote']).stdout(`${OID_A}\trefs/heads/main\n`);
    const r = unwrap(
      await s.remote.lsRemote(s.repo, 'origin', {
        heads: true,
        tags: true,
        patterns: ['main', 'refs/tags/v*'],
      }),
    );
    expect(r.refs).toHaveLength(1);
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'ls-remote',
      '--symref',
      '--heads',
      '--tags',
      '--end-of-options',
      'origin',
      'main',
      'refs/tags/v*',
    ]);
  });

  it('a URL works without a repository; a name needs one', async () => {
    const s = fakeStack();
    s.spawner.on(['ls-remote']).stdout('');
    unwrap(await s.remote.lsRemote(null, 'https://example.com/r.git'));
    expect(s.spawner.calls[0]?.spec.cwd).toBeUndefined();
    expectErr(await s.remote.lsRemote(null, 'origin'), 'InvalidArgument');
  });

  it('refuses bad targets and patterns', async () => {
    const s = fakeStack();
    expectErr(await s.remote.lsRemote(s.repo, '-x'), 'InvalidArgument');
    expectErr(await s.remote.lsRemote(s.repo, 'ext::sh'), 'InvalidArgument');
    expectErr(await s.remote.lsRemote(s.repo, 'origin', { patterns: ['-p'] }), 'InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('classifies failures and reports parse errors', async () => {
    const s = fakeStack();
    s.spawner
      .on(['ls-remote'])
      .stderr("fatal: 'nope' does not appear to be a git repository\n")
      .exit(128);
    s.spawner.on(['ls-remote']).stdout('garbage\n');
    expectErr(await s.remote.lsRemote(s.repo, 'nope'), 'NotFound');
    expectErr(await s.remote.lsRemote(s.repo, 'origin'), 'ParseError');
  });

  it('is killed by the watchdog when the remote hangs', async () => {
    const s = fakeStack({ deps: { stallTimeoutMs: 50 } });
    s.spawner.on(['ls-remote']).hang();
    const pending = s.remote.lsRemote(s.repo, 'origin');
    for (let i = 0; i < 20; i++) await Promise.resolve();
    await s.clock.advance(50);
    const e = expectErr(await pending, 'Timeout');
    expect(e.details['reason']).toBe('networkStalled');
  });
});

describe('lfsPatterns', () => {
  it('extracts filter=lfs patterns (quoted, CRLF, comments, macros)', () => {
    const attrs = [
      '# comment',
      '*.psd filter=lfs diff=lfs merge=lfs -text',
      '"my files/*.bin" filter=lfs',
      '*.txt text',
      '[attr]binary -diff -merge -text',
      'nofilter',
      '"unterminated filter=lfs',
      '*.zip\tfilter=lfs\r',
      '',
    ].join('\n');
    expect(lfsPatterns(attrs)).toEqual(['*.psd', 'my files/*.bin', '*.zip']);
    expect(lfsPatterns('')).toEqual([]);
    expect(lfsPatterns('*.a -filter=lfs\n*.b filter=lfsx\n')).toEqual([]);
  });
});

describe('lfsStatus', () => {
  it('worktree: installed from config, patterns from the root .gitattributes', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).stdout('filter.lfs.process\ngit-lfs filter-process\0');
    s.fs.seed({ '/work/my repo/.gitattributes': '*.psd filter=lfs diff=lfs merge=lfs -text\n' });
    expect(unwrap(await s.remote.lfsStatus(s.repo))).toEqual({
      installed: true,
      tracked: true,
      patterns: ['*.psd'],
    });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'config',
      '-z',
      '--get-regexp',
      '--end-of-options',
      '^filter\\.lfs\\.(process|smudge)$',
    ]);
  });

  it('not installed and no .gitattributes', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).exit(1);
    expect(unwrap(await s.remote.lfsStatus(s.repo))).toEqual({
      installed: false,
      tracked: false,
      patterns: [],
    });
  });

  it('bare repository reads HEAD:.gitattributes (missing → none)', async () => {
    const s = fakeStack({ bare: true });
    s.spawner.on(['config']).exit(1).times(2);
    s.spawner.on(['cat-file']).stdout('*.bin filter=lfs\n');
    s.spawner
      .on(['cat-file'])
      .stderr("fatal: path '.gitattributes' does not exist in 'HEAD'\n")
      .exit(128);
    expect(unwrap(await s.remote.lfsStatus(s.repo)).patterns).toEqual(['*.bin']);
    expect(unwrap(await s.remote.lfsStatus(s.repo)).tracked).toBe(false);
    expect(s.argvs()[1]).toEqual([
      '--literal-pathspecs',
      'cat-file',
      '-p',
      '--end-of-options',
      'HEAD:.gitattributes',
    ]);
  });

  it('propagates config, read and cat-file failures', async () => {
    const s = fakeStack();
    s.spawner.on(['config']).stderr('fatal: bad config\n').exit(128);
    expectErr(await s.remote.lfsStatus(s.repo), 'GitFailed');
    s.spawner.on(['config']).exit(1);
    s.fs.seed({ '/work/my repo/.gitattributes': 'x' });
    s.fs.failNext('readText', 'Io');
    expectErr(await s.remote.lfsStatus(s.repo), 'Io');
    const b = fakeStack({ bare: true });
    b.spawner.on(['config']).exit(1);
    b.spawner.on(['cat-file']).stderr('fatal: not a git repository\n').exit(129);
    expectErr(await b.remote.lfsStatus(b.repo), 'NotARepository');
  });
});
