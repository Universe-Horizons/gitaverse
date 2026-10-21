import { describe, expect, it } from 'vitest';

import { OID_A, OID_B, fakeStack } from './__fixtures__/fake-stack.js';
import { parseVerifyOutput } from './commit.js';

const hooksDir = '/work/my repo/.git/hooks';

function scriptHead(s: ReturnType<typeof fakeStack>, oid = OID_B): void {
  s.spawner.on(['rev-parse', '-q', '--verify']).stdout(`${oid}\n`);
}

describe('CommitCli.commit argv', () => {
  it('passes the message on stdin with -F -, never in argv', async () => {
    const s = fakeStack();
    s.spawner.on(['commit']).exit(0);
    scriptHead(s);
    const message = 'Subject --amend $(rm -rf /)\n\nBody "quoted"\n';
    const r = await s.engine.commit.commit(s.repo, { message });
    expect(r).toEqual({ ok: true, value: OID_B });
    expect(s.argvs()[0]).toEqual(['--literal-pathspecs', 'commit', '-F', '-']);
    expect(s.stdinOf(0)).toBe(message);
    expect(s.spawner.calls.flatMap((c) => c.args).some((a) => a.includes('Subject'))).toBe(false);
  });

  it('maps every option to its flag', async () => {
    const s = fakeStack();
    s.spawner.on(['commit']).exit(0);
    scriptHead(s);
    await s.engine.commit.commit(s.repo, {
      message: 'm',
      amend: true,
      noVerify: true,
      sign: true,
      allowEmpty: true,
      author: { name: 'Zoë <x>', email: 'z@example.com' },
      resetAuthor: true,
      date: '2020-01-02T03:04:05Z',
    });
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'commit',
      '-F',
      '-',
      '--amend',
      '--no-verify',
      '-S',
      '--allow-empty',
      '--author=Zoë x <z@example.com>',
      '--reset-author',
      '--date=2020-01-02T03:04:05Z',
    ]);
  });

  it('signs per the sign option: true -S, false --no-gpg-sign, default nothing', async () => {
    const s = fakeStack();
    s.spawner.on(['commit']).exit(0).times(3);
    s.spawner.on(['rev-parse']).stdout(`${OID_A}\n`).times(3);
    for (const sign of [true, false, 'default'] as const) {
      await s.engine.commit.commit(s.repo, { message: 'm', sign });
    }
    const commits = s.argvs().filter((a) => a.includes('commit'));
    expect(commits.map((a) => a.slice(4))).toEqual([['-S'], ['--no-gpg-sign'], []]);
  });

  it('refuses empty messages, NUL and resetAuthor without amend before spawning', async () => {
    const s = fakeStack();
    for (const opts of [
      { message: '' },
      { message: ' \n\t' },
      { message: 'a\0b' },
      { message: 'm', resetAuthor: true },
    ]) {
      const r = await s.engine.commit.commit(s.repo, opts);
      expect(r.ok ? '' : r.error.code).toBe('InvalidArgument');
    }
    expect(s.spawner.calls).toHaveLength(0);
  });

  it('classifies nothing to commit, unmerged files, amend-empty and empty message', async () => {
    const s = fakeStack();
    s.spawner.on(['commit']).stdout('nothing to commit, working tree clean\n').exit(1);
    s.spawner
      .on(['commit'])
      .stderr('error: Committing is not possible because you have unmerged files.\n')
      .exit(128);
    s.spawner
      .on(['commit'])
      .stderr('You asked to amend the most recent commit, but doing so would make\nit empty.\n')
      .exit(1);
    s.spawner.on(['commit']).stderr('Aborting commit due to empty commit message.\n').exit(1);
    s.spawner.on(['rev-parse', '-q', '--verify']).exit(1).persist();
    s.spawner.on(['config']).exit(1).persist();
    const codes: string[] = [];
    for (let i = 0; i < 4; i++) {
      const r = await s.engine.commit.commit(s.repo, { message: 'm' });
      codes.push(r.ok ? 'ok' : r.error.code);
    }
    expect(codes).toEqual(['NothingToCommit', 'Conflict', 'NothingToCommit', 'InvalidArgument']);
  });

  it('maps a signing failure to AuthFailed', async () => {
    const s = fakeStack();
    s.spawner
      .on(['commit'])
      .stderr('error: gpg failed to sign the data\nfatal: failed to write commit object\n')
      .exit(128);
    const r = await s.engine.commit.commit(s.repo, { message: 'm', sign: true });
    expect(r.ok ? '' : r.error.code).toBe('AuthFailed');
  });

  it('reports HookRejected with the hook output when an enabled commit hook exists', async () => {
    const s = fakeStack();
    s.fs.seed({
      [`${hooksDir}/pre-commit`]: '#!/bin/sh\nexit 1\n',
      [`${hooksDir}/pre-push.sample`]: '',
    });
    s.fs.chmod(`${hooksDir}/pre-commit`, 0o755);
    s.spawner.on(['commit']).stderr('lint failed: 3 problems\n').exit(1);
    s.spawner.on(['config', '--type=path']).exit(1);
    const r = await s.engine.commit.commit(s.repo, { message: 'm' });
    expect(r.ok ? '' : r.error.code).toBe('HookRejected');
    if (!r.ok) {
      expect(r.error.details['hookOutput']).toBe('lint failed: 3 problems\n');
      expect(r.error.details['hooks']).toEqual(['pre-commit']);
      expect(r.error.details.exitCode).toBe(1);
    }
  });

  it('does not blame skipped hooks with noVerify, nor disabled hooks', async () => {
    const s = fakeStack();
    s.fs.seed({ [`${hooksDir}/pre-commit`]: 'x', [`${hooksDir}/commit-msg`]: 'x' });
    s.fs.chmod(`${hooksDir}/pre-commit`, 0o755);
    s.fs.chmod(`${hooksDir}/commit-msg`, 0o644);
    s.spawner.on(['commit']).stderr('weird failure\n').exit(1);
    s.spawner.on(['config', '--type=path']).exit(1);
    const r = await s.engine.commit.commit(s.repo, { message: 'm', noVerify: true });
    expect(r.ok ? '' : r.error.code).toBe('GitFailed');
  });

  it('keeps GitFailed when the hooks cannot be listed or none exist', async () => {
    const s = fakeStack();
    s.spawner.on(['commit']).stderr('odd\n').exit(1).times(2);
    s.spawner.on(['config', '--type=path']).stderr('fatal: bad config line 1\n').exit(128);
    s.spawner.on(['config', '--type=path']).exit(1);
    const a = await s.engine.commit.commit(s.repo, { message: 'm' });
    const b = await s.engine.commit.commit(s.repo, { message: 'm' });
    expect([a.ok ? '' : a.error.code, b.ok ? '' : b.error.code]).toEqual([
      'GitFailed',
      'GitFailed',
    ]);
  });

  it('fails with Internal when HEAD is unborn after a successful commit', async () => {
    const s = fakeStack();
    s.spawner.on(['commit']).exit(0);
    s.spawner.on(['rev-parse']).exit(1);
    const r = await s.engine.commit.commit(s.repo, { message: 'm' });
    expect(r.ok ? '' : r.error.code).toBe('Internal');
  });
});

describe('CommitCli.verify', () => {
  it('runs verify-commit --raw and parses its stderr', async () => {
    const s = fakeStack();
    s.spawner
      .on(['verify-commit'])
      .stderr(
        '[GNUPG:] NEWSIG\n[GNUPG:] GOODSIG ABCDEF0123456789 Ada <ada@example.com>\n[GNUPG:] VALIDSIG FPR123 2020-01-01\n[GNUPG:] TRUST_ULTIMATE 0 pgp\n',
      )
      .exit(0);
    const r = await s.engine.commit.verify(s.repo, OID_A);
    expect(s.argvs()[0]).toEqual([
      '--literal-pathspecs',
      'verify-commit',
      '--raw',
      '--end-of-options',
      OID_A,
    ]);
    expect(r).toEqual({
      ok: true,
      value: { state: 'good', key: 'FPR123', signer: 'Ada <ada@example.com>' },
    });
  });

  it("reports 'none' for an unsigned commit, NotFound for a missing one, GitFailed for unreadable output", async () => {
    const s = fakeStack();
    s.spawner.on(['verify-commit']).exit(1);
    s.spawner.on(['verify-commit']).stderr(`error: ${OID_A}: unable to read file.\n`).exit(1);
    s.spawner
      .on(['verify-commit'])
      .stderr('error: cannot run gpg: No such file or directory\n')
      .exit(1);
    expect(await s.engine.commit.verify(s.repo, OID_A)).toEqual({
      ok: true,
      value: { state: 'none' },
    });
    const missing = await s.engine.commit.verify(s.repo, OID_A);
    expect(missing.ok ? '' : missing.error.code).toBe('NotFound');
    const r = await s.engine.commit.verify(s.repo, OID_A);
    expect(r.ok ? '' : r.error.code).toBe('GitFailed');
  });
});

describe('parseVerifyOutput', () => {
  const g = (lines: string[]): string => lines.map((l) => `[GNUPG:] ${l}`).join('\n');
  it.each([
    [
      g(['GOODSIG K1 Ann', 'TRUST_UNDEFINED 0 pgp']),
      1,
      { state: 'untrusted', key: 'K1', signer: 'Ann' },
    ],
    [g(['GOODSIG K1 Ann', 'TRUST_NEVER 0']), 1, { state: 'untrusted', key: 'K1', signer: 'Ann' }],
    [g(['BADSIG K2 Bob']), 1, { state: 'bad', key: 'K2', signer: 'Bob' }],
    [
      g(['ERRSIG K3 1 8 00 1600000000 9 FPR', 'NO_PUBKEY K3']),
      1,
      { state: 'missingKey', key: 'K3' },
    ],
    [g(['ERRSIG K4 1 8 00 1600000000 4']), 1, { state: 'missingKey', key: 'K4' }],
    [g(['EXPSIG K5 Cy', 'VALIDSIG F5 x']), 1, { state: 'expired', key: 'F5', signer: 'Cy' }],
    [g(['EXPKEYSIG K6 Di']), 1, { state: 'expiredKey', key: 'K6', signer: 'Di' }],
    [g(['REVKEYSIG K7 Ed']), 1, { state: 'revoked', key: 'K7', signer: 'Ed' }],
    [g(['GOODSIG K8']), 0, { state: 'good', key: 'K8' }],
    [g(['NEWSIG']), 1, { state: 'bad' }],
    [
      'Good "git" signature for ada@example.com with ED25519 key SHA256:abc\n',
      0,
      { state: 'good', signer: 'ada@example.com', key: 'SHA256:abc' },
    ],
    [
      'Good "git" signature with ED25519 key SHA256:abc\nNo principal matched.\n',
      1,
      { state: 'untrusted', key: 'SHA256:abc' },
    ],
    ['No principal matched.\n', 1, { state: 'untrusted' }],
    [
      'error: gpg.ssh.allowedSignersFile needs to be configured and exist for ssh signature verification\n',
      1,
      { state: 'missingKey' },
    ],
    ['Signature verification failed: incorrect signature\n', 1, { state: 'bad' }],
    ['Could not verify signature.\n', 1, { state: 'bad' }],
    ['', 0, { state: 'good' }],
    ['', 1, { state: 'none' }],
    ['\r\n', 1, { state: 'none' }],
  ])('%j (exit %i)', (stderr, exit, expected) => {
    expect(parseVerifyOutput(exit, stderr)).toEqual(expected);
  });

  it('returns undefined for unrecognised failure output', () => {
    expect(parseVerifyOutput(1, 'gpg: some new failure\n')).toBeUndefined();
  });

  it('handles CRLF status lines', () => {
    expect(parseVerifyOutput(0, '[GNUPG:] GOODSIG K Ann\r\n[GNUPG:] TRUST_FULLY 0\r\n')).toEqual({
      state: 'good',
      key: 'K',
      signer: 'Ann',
    });
  });
});
