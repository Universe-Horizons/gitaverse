import { describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRefName,
  unsafeRepoRelativePath,
  unsafeRevspec,
} from '@git-averse/domain';

import { OID_A, OID_B, OID_C, fakeStack } from './__fixtures__/fake-stack.js';
import { resetStrategies } from './reset.js';

const ref = unsafeRefName;
const rev = unsafeRevspec;

async function code(p: Promise<{ ok: boolean; error?: { code: string } }>): Promise<string> {
  const r = await p;
  return r.ok ? 'ok' : (r.error?.code ?? '?');
}

describe('ResetCli (one strategy per mode)', () => {
  it.each([
    ['soft', '--soft'],
    ['mixed', '--mixed'],
    ['hard', '--hard'],
    ['keep', '--keep'],
  ] as const)('%s → git reset -q %s <target> --', async (mode, flag) => {
    const s = fakeStack();
    s.spawner.on(['reset']).exit(0);
    expect(await code(s.engine.reset.reset(s.repo, { target: rev('HEAD~2'), mode }))).toBe('ok');
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'reset', '-q', flag, 'HEAD~2', '--']);
    expect(resetStrategies[mode].flag).toBe(flag);
  });

  it('resets paths without a mode flag (mixed only)', async () => {
    const s = fakeStack();
    s.spawner.on(['reset']).exit(0);
    await s.engine.reset.reset(s.repo, {
      target: rev('HEAD'),
      mode: 'mixed',
      paths: [{ path: 'a b' }],
    });
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'reset', '-q', 'HEAD', '--', 'a b']);
    for (const mode of ['soft', 'hard', 'keep'] as const) {
      expect(
        await code(
          s.engine.reset.reset(s.repo, { target: rev('HEAD'), mode, paths: [{ path: 'a' }] }),
        ),
      ).toBe('InvalidArgument');
    }
    // An empty path list is a whole reset.
    s.spawner.on(['reset']).exit(0);
    await s.engine.reset.reset(s.repo, { target: rev('HEAD'), mode: 'hard', paths: [] });
    expect(s.argvs()[1]).toEqual(['--literal-pathspecs', 'reset', '-q', '--hard', 'HEAD', '--']);
  });

  it('refuses an unknown mode and maps --keep refusals to WouldOverwrite', async () => {
    const s = fakeStack();
    // An untyped caller may pass anything.
    expect(
      await code(s.engine.reset.reset(s.repo, { target: rev('HEAD'), mode: 'medium' as 'soft' })),
    ).toBe('InvalidArgument');
    s.spawner
      .on(['reset'])
      .stderr(
        "error: Entry 'a' not uptodate. Cannot merge.\nfatal: Could not reset index file to revision 'x'.\n",
      )
      .exit(128);
    expect(await code(s.engine.reset.reset(s.repo, { target: rev('x'), mode: 'keep' }))).toBe(
      'WouldOverwrite',
    );
    s.spawner
      .on(['reset'])
      .stderr("fatal: Failed to resolve 'nope' as a valid revision.\n")
      .exit(128);
    expect(await code(s.engine.reset.reset(s.repo, { target: rev('nope'), mode: 'hard' }))).toBe(
      'UnknownRevision',
    );
  });
});

describe('RevertCli', () => {
  it('reverts with --no-edit and the options', async () => {
    const s = fakeStack();
    s.spawner.on(['revert']).exit(0).times(2);
    await s.engine.revert.revert(s.repo, { oids: [OID_A, OID_B] });
    await s.engine.revert.revert(s.repo, { oids: [OID_C], noCommit: true, mainline: 2 });
    expect(s.argvs()).toEqual([
      ['--literal-pathspecs', 'revert', '--no-edit', '--end-of-options', OID_A, OID_B],
      [
        '--literal-pathspecs',
        'revert',
        '--no-edit',
        '--no-commit',
        '-m',
        '2',
        '--end-of-options',
        OID_C,
      ],
    ]);
  });

  it('validates input and maps failures', async () => {
    const s = fakeStack();
    expect(await code(s.engine.revert.revert(s.repo, { oids: [] }))).toBe('InvalidArgument');
    expect(await code(s.engine.revert.revert(s.repo, { oids: [OID_A], mainline: 0 }))).toBe(
      'InvalidArgument',
    );
    s.spawner
      .on(['revert'])
      .stderr(`error: could not revert ${OID_A.slice(0, 7)}... x\nhint: after resolving\n`)
      .exit(1);
    s.spawner
      .on(['revert'])
      .stderr(
        `error: commit ${OID_A} is a merge but no -m option was given.\nfatal: revert failed\n`,
      )
      .exit(128);
    s.spawner
      .on(['revert'])
      .stderr(`error: mainline was specified but commit ${OID_A} is not a merge.\n`)
      .exit(128);
    s.spawner
      .on(['revert'])
      .stderr('error: your local changes would be overwritten by revert.\n')
      .exit(128);
    const codes = [];
    for (let i = 0; i < 4; i++)
      codes.push(await code(s.engine.revert.revert(s.repo, { oids: [OID_A] })));
    expect(codes).toEqual(['Conflict', 'InvalidArgument', 'InvalidArgument', 'GitFailed']);
  });
});

describe('RefUpdateCli', () => {
  it('passes CAS arguments to update-ref with --create-reflog', async () => {
    const s = fakeStack();
    s.spawner.on(['update-ref']).exit(0).persist();
    const u = s.engine.refUpdate;
    await u.update(s.repo, ref('refs/heads/x'), OID_A, OID_B, 'undo: x\nmore');
    await u.update(s.repo, ref('refs/heads/x'), OID_A, null, 'create');
    await u.update(s.repo, 'HEAD', OID_A, undefined, 'move');
    await u.delete(s.repo, ref('refs/heads/x'), OID_B);
    await u.delete(s.repo, ref('refs/heads/x'));
    expect(s.argvs()).toEqual([
      [
        '--literal-pathspecs',
        'update-ref',
        '--create-reflog',
        '-m',
        'undo: x more',
        '--end-of-options',
        'refs/heads/x',
        OID_A,
        OID_B,
      ],
      [
        '--literal-pathspecs',
        'update-ref',
        '--create-reflog',
        '-m',
        'create',
        '--end-of-options',
        'refs/heads/x',
        OID_A,
        '0'.repeat(40),
      ],
      [
        '--literal-pathspecs',
        'update-ref',
        '--create-reflog',
        '-m',
        'move',
        '--end-of-options',
        'HEAD',
        OID_A,
      ],
      ['--literal-pathspecs', 'update-ref', '-d', '--end-of-options', 'refs/heads/x', OID_B],
      ['--literal-pathspecs', 'update-ref', '-d', '--end-of-options', 'refs/heads/x'],
    ]);
  });

  it('uses the sha256 null id for expectedOld null', async () => {
    const s = fakeStack();
    s.spawner.on(['update-ref']).exit(0);
    const repo = { ...s.repo, objectFormat: 'sha256' as const };
    const o = unsafeOid('e'.repeat(64));
    await s.engine.refUpdate.update(repo, ref('refs/heads/x'), o, null, 'c');
    expect(s.argvs()[0]?.slice(-2)).toEqual([o, '0'.repeat(64)]);
  });

  it('maps CAS failures to PreconditionFailed', async () => {
    const s = fakeStack();
    s.spawner
      .on(['update-ref'])
      .stderr(
        `fatal: update_ref failed for ref 'refs/heads/x': cannot lock ref 'refs/heads/x': is at ${OID_C} but expected ${OID_B}\n`,
      )
      .exit(128);
    s.spawner
      .on(['update-ref'])
      .stderr(
        "fatal: update_ref failed for ref 'refs/heads/x': cannot lock ref 'refs/heads/x': reference already exists\n",
      )
      .exit(128);
    s.spawner
      .on(['update-ref'])
      .stderr("error: cannot lock ref 'refs/heads/x': unable to resolve reference 'refs/heads/x'\n")
      .exit(1);
    const u = s.engine.refUpdate;
    expect(await code(u.update(s.repo, ref('refs/heads/x'), OID_A, OID_B, 'r'))).toBe(
      'PreconditionFailed',
    );
    expect(await code(u.update(s.repo, ref('refs/heads/x'), OID_A, null, 'r'))).toBe(
      'PreconditionFailed',
    );
    expect(await code(u.delete(s.repo, ref('refs/heads/x'), OID_B))).toBe('PreconditionFailed');
  });

  it('validates refs, reasons and index files before spawning', async () => {
    const s = fakeStack();
    const u = s.engine.refUpdate;
    // Invalid names reach the port only from untyped callers.
    const bad = 'refs/heads/a..b' as typeof OID_A & ReturnType<typeof ref>;
    expect(await code(u.update(s.repo, bad, OID_A, null, 'r'))).toBe('InvalidArgument');
    expect(await code(u.update(s.repo, ref('refs/heads/x'), OID_A, null, '\n'))).toBe(
      'InvalidArgument',
    );
    expect(await code(u.delete(s.repo, bad))).toBe('InvalidArgument');
    expect(await code(u.symbolicUpdate(s.repo, bad, ref('refs/heads/x')))).toBe('InvalidArgument');
    expect(await code(u.symbolicUpdate(s.repo, 'HEAD', bad))).toBe('InvalidArgument');
    expect(await code(u.writeTree(s.repo, { indexFile: 'rel.index' }))).toBe('InvalidArgument');
    expect(await code(u.readTree(s.repo, OID_A, { indexFile: 'a\0b' }))).toBe('InvalidArgument');
    expect(await code(u.readTree(s.repo, '-x' as typeof OID_A, {}))).toBe('InvalidArgument');
    expect(await code(u.commitTree(s.repo, OID_A, [], 'a\0b'))).toBe('InvalidArgument');
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('runs symbolic-ref, write-tree and read-tree with GIT_INDEX_FILE only when asked', async () => {
    const s = fakeStack();
    s.spawner.on(['symbolic-ref']).exit(0);
    s.spawner.on(['write-tree']).stdout(`${OID_A}\n`).times(2);
    s.spawner.on(['read-tree']).exit(0).times(2);
    const u = s.engine.refUpdate;
    await u.symbolicUpdate(s.repo, 'HEAD', ref('refs/heads/y'));
    expect(await u.writeTree(s.repo)).toEqual({ ok: true, value: OID_A });
    expect(await u.writeTree(s.repo, { indexFile: '/tmp/backup.index' })).toEqual({
      ok: true,
      value: OID_A,
    });
    await u.readTree(s.repo, rev('HEAD^{tree}'), { reset: true });
    await u.readTree(s.repo, OID_B, { indexFile: '/tmp/backup.index' });
    expect(s.argvs()).toEqual([
      [
        '--literal-pathspecs',
        'symbolic-ref',
        '-m',
        'git-averse: symbolic-ref',
        '--end-of-options',
        'HEAD',
        'refs/heads/y',
      ],
      ['--literal-pathspecs', 'write-tree'],
      ['--literal-pathspecs', 'write-tree'],
      ['--literal-pathspecs', 'read-tree', '--reset', '--end-of-options', 'HEAD^{tree}'],
      ['--literal-pathspecs', 'read-tree', '--end-of-options', OID_B],
    ]);
    expect(s.envOf(1)['GIT_INDEX_FILE']).toBeUndefined();
    expect(s.envOf(2)['GIT_INDEX_FILE']).toBe('/tmp/backup.index');
    expect(s.envOf(3)['GIT_INDEX_FILE']).toBeUndefined();
    expect(s.envOf(4)['GIT_INDEX_FILE']).toBe('/tmp/backup.index');
  });

  it('accepts a Windows index file path on win32', async () => {
    const s = fakeStack({ platform: 'win32' });
    s.spawner.on(['write-tree']).stdout(`${OID_A}\n`);
    expect(
      await code(s.engine.refUpdate.writeTree(s.repo, { indexFile: 'C:\\tmp\\b.index' })),
    ).toBe('ok');
    expect(s.envOf(0)['GIT_INDEX_FILE']).toBe('C:\\tmp\\b.index');
    expect(
      await code(s.engine.refUpdate.writeTree(s.repo, { indexFile: 'relative\\b.index' })),
    ).toBe('InvalidArgument');
  });

  it('writes commits, trees and blobs through stdin', async () => {
    const s = fakeStack();
    s.spawner.on(['commit-tree']).stdout(`${OID_C}\n`);
    s.spawner.on(['mktree']).stdout(`${OID_B}\n`);
    s.spawner.on(['hash-object']).stdout(`${OID_A}\n`);
    const u = s.engine.refUpdate;
    const msg = 'snapshot --amend\n';
    expect(await u.commitTree(s.repo, OID_A, [OID_B, OID_C], msg)).toEqual({
      ok: true,
      value: OID_C,
    });
    expect(
      await u.mktree(s.repo, [
        { path: unsafeRepoRelativePath('a b'), mode: '100644', type: 'blob', oid: OID_A },
        { path: unsafeRepoRelativePath('d'), mode: '040000', type: 'tree', oid: OID_B },
        { path: unsafeRepoRelativePath('m'), mode: '160000', type: 'commit', oid: OID_C },
      ]),
    ).toEqual({ ok: true, value: OID_B });
    const data = new Uint8Array([0, 255, 10, 13]);
    expect(await u.hashObject(s.repo, data, { write: true })).toEqual({ ok: true, value: OID_A });
    const argv = s.argvs();
    expect(argv[0]).toEqual([
      '--literal-pathspecs',
      'commit-tree',
      '--no-gpg-sign',
      '-p',
      OID_B,
      '-p',
      OID_C,
      '-F',
      '-',
      '--end-of-options',
      OID_A,
    ]);
    expect(s.stdinOf(0)).toBe(msg);
    expect(argv[1]).toEqual(['--literal-pathspecs', 'mktree', '-z']);
    expect(s.stdinOf(1)).toBe(
      `100644 blob ${OID_A}\ta b\u0000040000 tree ${OID_B}\td\u0000160000 commit ${OID_C}\tm\u0000`,
    );
    expect(argv[2]).toEqual(['--literal-pathspecs', 'hash-object', '-w', '--stdin']);
    expect([...(s.spawner.calls[2]?.stdin ?? [])]).toEqual([0, 255, 10, 13]);
  });

  it('refuses bad tree entries and reports unparsable output', async () => {
    const s = fakeStack();
    const u = s.engine.refUpdate;
    expect(
      await code(
        u.mktree(s.repo, [
          { path: unsafeRepoRelativePath('a/b'), mode: '100644', type: 'blob', oid: OID_A },
        ]),
      ),
    ).toBe('InvalidArgument');
    expect(
      await code(
        u.mktree(s.repo, [
          { path: unsafeRepoRelativePath('a'), mode: '100644', type: 'tree', oid: OID_A },
        ]),
      ),
    ).toBe('InvalidArgument');
    s.spawner.on(['hash-object']).stdout('not an oid\n');
    expect(await code(u.hashObject(s.repo, new Uint8Array(), { write: true }))).toBe('ParseError');
  });

  it('refreshes the index (exit 1 is fine) and skips bare repositories', async () => {
    const s = fakeStack();
    s.spawner.on(['update-index']).stdout('a: needs update\n').exit(1);
    expect(await code(s.engine.refUpdate.updateIndexRefresh(s.repo))).toBe('ok');
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'update-index', '-q', '--refresh']);
    const bare = fakeStack({ bare: true });
    expect(await code(bare.engine.refUpdate.updateIndexRefresh(bare.repo))).toBe('ok');
    expect(bare.spawner.calls).toHaveLength(0);
  });
});
