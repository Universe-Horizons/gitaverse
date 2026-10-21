import { describe, expect, it, vi } from 'vitest';

import { parseOid, type SignatureStatus } from '@git-averse/domain';
import { AppError, err, ok } from '@git-averse/kernel';
import type { CommitPort, GpgKey, GpgPort } from '@git-averse/ports';
import { FakeEnv, InMemoryFileSystem, scriptedPort } from '@git-averse/testing';

import type { CommandExecutor } from '../commands/index.js';

import { FakeConfig, info, sessionOf } from './__fixtures__/fake-config.js';
import { SigningService, type SigningServiceDeps } from './service.js';
import type { SigningConfig } from './types.js';

const blob = 'AAAAC3NzaC1lZDI1NTE5AAAAIOnePieceOfTestKeyMaterial1111111111111111';
const blob2 = 'AAAAC3NzaC1lZDI1NTE5AAAAIOtwoPieceOfTestKeyMaterial2222222222222222';
const oid = (() => {
  const r = parseOid('a'.repeat(40));
  if (!r.ok) throw new Error('bad oid');
  return r.value;
})();

const gpgKey: GpgKey = {
  keyId: '0123456789ABCDEF',
  fingerprint: 'FEDCBA9876543210FEDCBA98' + '0123456789ABCDEF',
  userIds: ['Ada <ada@example.com>'],
  algorithm: 'ed25519',
  created: 1_700_000_000,
  canSign: true,
  validity: 'valid',
};

function gpgPort() {
  return scriptedPort<GpgPort>('gpg');
}

function setup(deps: Partial<SigningServiceDeps> = {}) {
  const config = new FakeConfig();
  const gpg = gpgPort();
  const fs = new InMemoryFileSystem();
  const env = new FakeEnv();
  const service = new SigningService({ gpg, fs, env, ...deps });
  const session = sessionOf({ config });
  return { config, gpg, fs, env, service, session };
}

const base: SigningConfig = {
  format: 'openpgp',
  key: '0123456789ABCDEF',
  signCommits: true,
  signTags: false,
  scope: 'local',
};

describe('SigningService.configure', () => {
  it('writes exactly the openpgp preset at local scope', async () => {
    const { config, service, session } = setup();
    const r = await service.configure(session, base);
    expect(r.ok && r.value.value).toBeUndefined();
    expect(config.log).toEqual([
      'set gpg.format=openpgp@local',
      'set user.signingkey=0123456789ABCDEF@local',
      'set commit.gpgsign=true@local',
      'set tag.gpgsign=false@local',
    ]);
    expect(config.value('global', 'gpg.format')).toBeNull();
  });

  it('writes at global scope only when asked, with gpg.program', async () => {
    const { config, service, session } = setup();
    await service.configure(session, { ...base, scope: 'global', program: '/opt/gnupg/bin/gpg2' });
    expect(config.log).toContain('set gpg.program=/opt/gnupg/bin/gpg2@global');
    expect(config.log.every((l) => l.endsWith('@global'))).toBe(true);
    expect(config.value('local', 'user.signingkey')).toBeNull();
  });

  it('leaves gpg.program untouched when no program is given', async () => {
    const { config, service, session } = setup();
    config.seed('local', 'gpg.program', 'gpg');
    await service.configure(session, base);
    expect(config.value('local', 'gpg.program')).toBe('gpg');
    expect(config.log.some((l) => l.includes('gpg.program'))).toBe(false);
  });

  it('SSH: sets format, key, ssh program, default allowed signers file and creates it (local)', async () => {
    const { config, fs, service, session } = setup();
    const r = await service.configure(session, {
      format: 'ssh',
      key: '/home/test/.ssh/id_ed25519.pub',
      program: '/usr/bin/ssh-keygen',
      signCommits: true,
      signTags: true,
      scope: 'local',
    });
    expect(r.ok && r.value.warnings).toEqual([]);
    expect(config.log).toEqual([
      'set gpg.format=ssh@local',
      'set user.signingkey=/home/test/.ssh/id_ed25519.pub@local',
      'set gpg.ssh.program=/usr/bin/ssh-keygen@local',
      'set gpg.ssh.allowedSignersFile=/work/my repo/.git/allowed_signers@local',
      'set commit.gpgsign=true@local',
      'set tag.gpgsign=true@local',
    ]);
    expect(await fs.exists('/work/my repo/.git/allowed_signers')).toBe(true);
  });

  it('SSH at global scope defaults the allowed signers file under ~/.config/git', async () => {
    const { config, fs, service, session } = setup();
    await service.configure(session, { ...base, format: 'ssh', key: 'k.pub', scope: 'global' });
    expect(config.value('global', 'gpg.ssh.allowedSignersFile')).toBe(
      '/home/test/.config/git/allowed_signers',
    );
    expect(await fs.exists('/home/test/.config/git/allowed_signers')).toBe(true);
  });

  it('SSH on Windows uses backslashes for the default file', async () => {
    const env = new FakeEnv({ platform: 'win32' });
    const fs = new InMemoryFileSystem({ windows: true });
    const { config, session, service } = setup({ env, fs });
    await service.configure(session, { ...base, format: 'ssh', key: 'k.pub', scope: 'global' });
    expect(config.value('global', 'gpg.ssh.allowedSignersFile')).toBe(
      'C:\\Users\\test\\.config\\git\\allowed_signers',
    );
  });

  it('SSH treats an empty configured allowed signers file as unset', async () => {
    const { config, fs, service, session } = setup();
    config.seed('local', 'gpg.ssh.allowedSignersFile', '');
    await service.configure(session, { ...base, format: 'ssh', key: 'k.pub' });
    expect(config.value('local', 'gpg.ssh.allowedSignersFile')).toBe(
      '/work/my repo/.git/allowed_signers',
    );
    expect(await fs.exists('/work/my repo/.git/allowed_signers')).toBe(true);
  });

  it('SSH keeps an already configured file (any scope) and does not create files', async () => {
    const { config, fs, service, session } = setup();
    config.seed('global', 'gpg.ssh.allowedSignersFile', '~/signers');
    await service.configure(session, { ...base, format: 'ssh', key: 'k.pub' });
    expect(config.log.some((l) => l.includes('allowedSignersFile'))).toBe(false);
    expect(await fs.exists('/home/test/signers')).toBe(false);
  });

  it('SSH writes an explicit allowedSignersFile as given', async () => {
    const { config, service, session } = setup();
    await service.configure(session, {
      ...base,
      format: 'ssh',
      key: 'k.pub',
      allowedSignersFile: '/etc/signers',
    });
    expect(config.value('local', 'gpg.ssh.allowedSignersFile')).toBe('/etc/signers');
  });

  it('SSH writes a literal public key with the key:: prefix', async () => {
    const { config, service, session } = setup();
    await service.configure(session, {
      ...base,
      format: 'ssh',
      key: `ssh-ed25519 ${blob} me@host`,
    });
    expect(config.value('local', 'user.signingkey')).toBe(`key::ssh-ed25519 ${blob} me@host`);
  });

  it('warns (but succeeds) when the default allowed signers file cannot be created', async () => {
    const { fs, service, session, config } = setup();
    fs.failNext('mkdirp', 'Io');
    const r = await service.configure(session, { ...base, format: 'ssh', key: 'k.pub' });
    expect(r.ok && r.value.warnings.map((w) => w.code)).toEqual([
      'signing.allowedSignersNotCreated',
    ]);
    expect(config.value('local', 'gpg.format')).toBe('ssh');
  });

  it('turning signing off writes false, and a re-run replaces values instead of duplicating', async () => {
    const { config, service, session } = setup();
    await service.configure(session, base);
    await service.configure(session, { ...base, signCommits: false, key: 'ABCDEF01' });
    expect(config.value('local', 'commit.gpgsign')).toBe('false');
    expect(config.value('local', 'user.signingkey')).toBe('ABCDEF01');
  });

  it.each([
    ['empty key', { key: '' }],
    ['newline in key', { key: 'abc\ndef' }],
    ['padded key', { key: ' abc' }],
    ['huge key', { key: 'a'.repeat(5000) }],
    ['bad format', { format: 'x509' }],
    ['bad scope', { scope: 'system' }],
    ['non-boolean flag', { signCommits: 'yes' }],
    ['control char in program', { program: 'gpg\u0000' }],
  ])('rejects %s with InvalidArgument and writes nothing', async (_n, patch) => {
    const { config, service, session } = setup();
    const r = await service.configure(session, { ...base, ...patch } as unknown as SigningConfig);
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(config.log).toEqual([]);
  });

  it('rolls back keys already written when a later write fails, and returns the error', async () => {
    const { config, service, session } = setup();
    config.seed('local', 'gpg.format', 'ssh').seed('local', 'user.signingkey', 'OLD');
    config.failMutation = 3;
    const r = await service.configure(session, base);
    expect(!r.ok && r.error.code).toBe('Io');
    expect(config.value('local', 'gpg.format')).toBe('ssh');
    expect(config.value('local', 'user.signingkey')).toBe('OLD');
    expect(config.value('local', 'commit.gpgsign')).toBeNull();
  });

  it('answers Cancelled and writes nothing when the signal is already aborted', async () => {
    const { config, service, session } = setup();
    const ac = new AbortController();
    ac.abort();
    const r = await service.configure(session, base, { signal: ac.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(config.log).toEqual([]);
  });

  it('propagates a failing config read', async () => {
    const { config, service, session } = setup();
    config.failList = true;
    const r = await service.configure(session, base);
    expect(!r.ok && r.error.code).toBe('Io');
  });

  it('runs through the executor when one is wired, mapping the result to void', async () => {
    const run = vi
      .fn()
      .mockResolvedValue(
        ok({ opId: 'op-9', value: { previous: {} }, warnings: [], journalEntryId: 'op-9' }),
      );
    const { service, session, config } = setup({
      executor: { run } as Pick<CommandExecutor, 'run'>,
    });
    const r = await service.configure(session, base);
    expect(r).toEqual({
      ok: true,
      value: { opId: 'op-9', value: undefined, warnings: [], journalEntryId: 'op-9' },
    });
    expect(run).toHaveBeenCalledWith(
      session,
      { type: 'signing.configure', params: base },
      undefined,
    );
    expect(config.log).toEqual([]);
  });

  it('passes the default allowed signers file to the executor and surfaces its errors', async () => {
    const run = vi.fn().mockResolvedValue(err(AppError.cancelled()));
    const { service, session } = setup({ executor: { run } as Pick<CommandExecutor, 'run'> });
    const r = await service.configure(
      session,
      { ...base, format: 'ssh', key: 'k.pub' },
      { priority: 'interactive' },
    );
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(run.mock.calls[0]?.[1]).toMatchObject({
      params: { allowedSignersFile: '/work/my repo/.git/allowed_signers' },
    });
  });
});

describe('SigningService.status', () => {
  it('reports defaults for an unconfigured repository', async () => {
    const { gpg, service, session } = setup();
    gpg.expectCall('version').returns(ok('2.4.4'));
    const r = await service.status(session);
    expect(r).toEqual({
      ok: true,
      value: {
        format: 'openpgp',
        signingKey: null,
        signCommits: false,
        signTags: false,
        program: null,
        allowedSignersFile: null,
        gpg: { available: true, version: '2.4.4' },
        problems: [],
      },
    });
  });

  it('reads the effective values (local wins over global) and boolean spellings', async () => {
    const { config, gpg, service, session } = setup();
    gpg.expectCall('version').returns(ok('2.4.4'));
    gpg.expectCall('listSecretKeys').returns(ok([gpgKey]));
    config
      .seed('global', 'user.signingkey', 'AAAA1111')
      .seed('local', 'user.signingkey', '0xABCDEF')
      .seed('global', 'commit.gpgsign', 'TRUE')
      .seed('local', 'tag.gpgsign', 'yes')
      .seed('local', 'gpg.program', 'gpg2');
    const r = await service.status(session);
    expect(r.ok && r.value).toMatchObject({
      signingKey: '0xABCDEF',
      signCommits: true,
      signTags: true,
      program: 'gpg2',
    });
  });

  it('reports a missing gpg program when signing is wanted (NotFound or null version)', async () => {
    for (const answer of [
      err(AppError.create({ code: 'NotFound', message: { key: 'k', fallback: 'no gpg' } })),
      ok(null),
    ]) {
      const { config, gpg, service, session } = setup();
      config.seed('local', 'commit.gpgsign', 'true').seed('local', 'user.signingkey', 'ABCDEF01');
      gpg.expectCall('version').returns(answer);
      const r = await service.status(session);
      expect(r.ok && r.value.gpg).toEqual({ available: false, version: null });
      expect(r.ok && r.value.problems.map((p) => p.code)).toEqual(['gpgMissing']);
    }
  });

  it('does not nag about gpg when signing is not wanted', async () => {
    const { gpg, service, session } = setup();
    gpg.expectCall('version').returns(ok(null));
    const r = await service.status(session);
    expect(r.ok && r.value.problems).toEqual([]);
  });

  it('propagates unexpected gpg and config failures', async () => {
    const a = setup();
    a.gpg
      .expectCall('version')
      .returns(err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } })));
    const r = await a.service.status(a.session);
    expect(!r.ok && r.error.code).toBe('Io');
    const b = setup();
    b.config.failList = true;
    const r2 = await b.service.status(b.session);
    expect(!r2.ok && r2.error.code).toBe('Io');
  });

  it('flags signing enabled without a key, and a key missing from the keyring', async () => {
    const a = setup();
    a.gpg.expectCall('version').returns(ok('2.4.4'));
    a.config.seed('local', 'commit.gpgsign', 'true');
    const r = await a.service.status(a.session);
    expect(r.ok && r.value.problems.map((p) => p.code)).toEqual(['noSigningKey']);

    const b = setup();
    b.gpg.expectCall('version').returns(ok('2.4.4'));
    b.gpg.expectCall('listSecretKeys').returns(ok([gpgKey]));
    b.config
      .seed('local', 'commit.gpgsign', 'true')
      .seed('local', 'user.signingkey', 'DEADBEEFDEADBEEF');
    const r2 = await b.service.status(b.session);
    expect(r2.ok && r2.value.problems.map((p) => p.code)).toEqual(['keyNotInKeyring']);
  });

  it('matches the key by key id, fingerprint tail or 0x prefix, case-insensitively', async () => {
    for (const key of [
      '0123456789abcdef',
      'fedcba9876543210fedcba980123456789abcdef',
      '0x0123456789ABCDEF',
    ]) {
      const a = setup();
      a.gpg.expectCall('version').returns(ok('2.4.4'));
      a.gpg.expectCall('listSecretKeys').returns(ok([gpgKey]));
      a.config.seed('local', 'commit.gpgsign', 'true').seed('local', 'user.signingkey', key);
      const r = await a.service.status(a.session);
      expect(r.ok && r.value.problems).toEqual([]);
    }
  });

  it('does not look up e-mail style keys in the keyring and propagates a keyring failure', async () => {
    const a = setup();
    a.gpg.expectCall('version').returns(ok('2.4.4'));
    a.config
      .seed('local', 'commit.gpgsign', 'true')
      .seed('local', 'user.signingkey', 'ada@example.com');
    const r = await a.service.status(a.session);
    expect(r.ok && r.value.problems).toEqual([]);
    a.gpg.verifyNoUnexpectedCalls();

    const b = setup();
    b.gpg.expectCall('version').returns(ok('2.4.4'));
    b.gpg
      .expectCall('listSecretKeys')
      .returns(err(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } })));
    b.config.seed('local', 'commit.gpgsign', 'true').seed('local', 'user.signingkey', 'DEADBEEF');
    const r2 = await b.service.status(b.session);
    expect(!r2.ok && r2.error.code).toBe('Io');
  });

  it('SSH: needs an allowed signers file that exists, and uses gpg.ssh.program', async () => {
    const a = setup();
    a.gpg.expectCall('version').returns(ok('2.4.4'));
    a.config
      .seed('local', 'gpg.format', 'ssh')
      .seed('local', 'commit.gpgsign', 'true')
      .seed('local', 'user.signingkey', 'k.pub')
      .seed('local', 'gpg.ssh.program', 'ssh-keygen')
      .seed('local', 'gpg.program', 'ignored');
    const r = await a.service.status(a.session);
    expect(r.ok && r.value.program).toBe('ssh-keygen');
    expect(r.ok && r.value.problems.map((p) => p.code)).toEqual(['allowedSignersNotConfigured']);

    const b = setup();
    b.gpg.expectCall('version').returns(ok(null));
    b.config
      .seed('local', 'gpg.format', 'ssh')
      .seed('local', 'tag.gpgsign', 'true')
      .seed('local', 'user.signingkey', 'k.pub')
      .seed('local', 'gpg.ssh.allowedSignersFile', '~/signers');
    const r2 = await b.service.status(b.session);
    expect(r2.ok && r2.value.problems.map((p) => p.code)).toEqual(['allowedSignersFileMissing']);
    await b.fs.mkdirp('/home/test');
    await b.fs.writeFileAtomic('/home/test/signers', '');
    b.gpg.expectCall('version').returns(ok(null));
    const r3 = await b.service.status(b.session);
    expect(r3.ok && r3.value.problems).toEqual([]);
    expect(r3.ok && r3.value.gpg.available).toBe(false);
  });

  it('SSH: resolves a relative allowed signers file against the worktree', async () => {
    const a = setup();
    a.gpg.expectCall('version').returns(ok(null));
    a.config
      .seed('local', 'gpg.format', 'SSH')
      .seed('local', 'commit.gpgsign', 'true')
      .seed('local', 'user.signingkey', 'k.pub')
      .seed('local', 'gpg.ssh.allowedSignersFile', 'signers');
    await a.fs.mkdirp('/work/my repo');
    await a.fs.writeFileAtomic('/work/my repo/signers', '');
    const r = await a.service.status(a.session);
    expect(r.ok && r.value.problems).toEqual([]);
    expect(r.ok && r.value.format).toBe('ssh');
  });

  it('reports x509 without problems and unknown formats as unsupported', async () => {
    const a = setup();
    a.gpg.expectCall('version').returns(ok('2.4.4'));
    a.config.seed('local', 'gpg.format', 'x509').seed('local', 'commit.gpgsign', 'true');
    const r = await a.service.status(a.session);
    expect(r.ok && r.value.format).toBe('x509');
    expect(r.ok && r.value.problems).toEqual([]);

    const b = setup();
    b.gpg.expectCall('version').returns(ok('2.4.4'));
    b.config.seed('local', 'gpg.format', 'weird');
    const r2 = await b.service.status(b.session);
    expect(r2.ok && r2.value.format).toBe('unknown');
    expect(r2.ok && r2.value.problems.map((p) => p.code)).toEqual(['unsupportedFormat']);
  });

  it('answers Cancelled for an aborted signal', async () => {
    const { service, session } = setup();
    const ac = new AbortController();
    ac.abort();
    const r = await service.status(session, { signal: ac.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
  });
});

describe('SigningService GPG keys', () => {
  it('lists secret keys from the port and passes NotFound through', async () => {
    const { gpg, service } = setup();
    gpg.expectCall('listSecretKeys').returns(ok([gpgKey]));
    expect(await service.listGpgKeys()).toEqual({ ok: true, value: [gpgKey] });
    gpg
      .expectCall('listSecretKeys')
      .returns(err(AppError.create({ code: 'NotFound', message: { key: 'k', fallback: 'x' } })));
    const r = await service.listGpgKeys();
    expect(!r.ok && r.error.code).toBe('NotFound');
  });

  it('generates a key through the port with the spec unchanged', async () => {
    const { gpg, service } = setup();
    const spec = {
      name: 'Ada Lovelace',
      email: 'ada@example.com',
      comment: 'work',
      expiresInDays: 365,
    };
    gpg.expectCall('generateKey', [spec]).returns(ok(gpgKey));
    expect(await service.generateGpgKey(spec)).toEqual({ ok: true, value: gpgKey });
    gpg.verifyAllExpectationsMet();
  });

  it.each([
    ['empty name', { name: ' ', email: 'a@b.c' }],
    ['control char in name', { name: 'a\nb', email: 'a@b.c' }],
    ['angle bracket in name', { name: 'a<b', email: 'a@b.c' }],
    ['no at sign', { name: 'A', email: 'nobody' }],
    ['space in email', { name: 'A', email: 'a b@c.d' }],
    ['bad comment', { name: 'A', email: 'a@b.c', comment: 'x\ny' }],
    ['zero expiry', { name: 'A', email: 'a@b.c', expiresInDays: 0 }],
    ['fractional expiry', { name: 'A', email: 'a@b.c', expiresInDays: 1.5 }],
    ['huge expiry', { name: 'A', email: 'a@b.c', expiresInDays: 99999 }],
  ])('rejects %s before calling gpg', async (_n, spec) => {
    const { gpg, service } = setup();
    const r = await service.generateGpgKey(spec);
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(gpg.calls).toEqual([]);
  });

  it('accepts a non-expiring key and unicode names', async () => {
    const { gpg, service } = setup();
    gpg.expectCall('generateKey').returns(ok(gpgKey));
    const r = await service.generateGpgKey({
      name: 'Zoë 例',
      email: 'z@例え.jp',
      expiresInDays: null,
    });
    expect(r.ok).toBe(true);
  });

  it('answers Cancelled for aborted signals without touching gpg', async () => {
    const { gpg, service } = setup();
    const ac = new AbortController();
    ac.abort();
    const a = await service.listGpgKeys({ signal: ac.signal });
    const b = await service.generateGpgKey({ name: 'A', email: 'a@b.c' }, { signal: ac.signal });
    expect([a, b].map((x) => !x.ok && x.error.code)).toEqual(['Cancelled', 'Cancelled']);
    expect(gpg.calls).toEqual([]);
  });
});

describe('SigningService.listSshKeys', () => {
  it('delegates to ~/.ssh', async () => {
    const { fs, service } = setup();
    await fs.mkdirp('/home/test/.ssh');
    await fs.writeFileAtomic('/home/test/.ssh/id.pub', `ssh-ed25519 ${blob} c\n`);
    await fs.writeFileAtomic('/home/test/.ssh/id', 'private');
    const r = await service.listSshKeys();
    expect(r.ok && r.value.map((k) => k.name)).toEqual(['id']);
  });
});

describe('SigningService.verify', () => {
  function withCommit(verify: CommitPort['verify']) {
    const config = new FakeConfig();
    const commit = { commit: vi.fn(), verify } as unknown as CommitPort;
    const gpg = gpgPort();
    const service = new SigningService({ gpg, fs: new InMemoryFileSystem(), env: new FakeEnv() });
    return { service, session: sessionOf({ config, commit }) };
  }

  it.each<SignatureStatus>([
    { state: 'good', signer: 'Ada', key: 'ABCDEF01' },
    { state: 'bad' },
    { state: 'untrusted', signer: 'Eve' },
    { state: 'expired' },
    { state: 'expiredKey' },
    { state: 'revoked' },
    { state: 'missingKey', key: 'FFFF0000' },
    { state: 'none' },
  ])('returns the engine status %j unchanged', async (status) => {
    const verify = vi.fn().mockResolvedValue(ok(status));
    const { service, session } = withCommit(verify);
    expect(await service.verify(session, oid)).toEqual({ ok: true, value: status });
    expect(verify).toHaveBeenCalledWith(info, oid, undefined);
  });

  it('passes engine errors through', async () => {
    const e = AppError.create({ code: 'UnknownRevision', message: { key: 'k', fallback: 'x' } });
    const { service, session } = withCommit(vi.fn().mockResolvedValue(err(e)));
    expect(await service.verify(session, oid)).toEqual({ ok: false, error: e });
  });

  it('answers Unsupported when the engine has no commit port, Cancelled when aborted', async () => {
    const a = setup();
    const r = await a.service.verify(a.session, oid);
    expect(!r.ok && r.error.code).toBe('Unsupported');
    const ac = new AbortController();
    ac.abort();
    const c = await a.service.verify(a.session, oid, { signal: ac.signal });
    expect(!c.ok && c.error.code).toBe('Cancelled');
  });
});

describe('SigningService.allowedSigners', () => {
  const ada = { name: 'Ada', email: 'ada@example.com' };
  const line = (b: string, c = 'ada'): string => `ssh-ed25519 ${b} ${c}`;

  async function configured(file = '/home/test/.config/git/allowed_signers') {
    const s = setup();
    s.config.seed('global', 'gpg.ssh.allowedSignersFile', file);
    return s;
  }

  it('requires the file to be configured', async () => {
    const { service, session } = setup();
    const results = await Promise.all([
      service.allowedSigners.read(session),
      service.allowedSigners.add(session, ada, line(blob)),
      service.allowedSigners.remove(session, ada),
    ]);
    expect(results.map((r) => !r.ok && r.error.code)).toEqual([
      'PreconditionFailed',
      'PreconditionFailed',
      'PreconditionFailed',
    ]);
    const empty = setup();
    empty.config.seed('local', 'gpg.ssh.allowedSignersFile', '');
    const r = await empty.service.allowedSigners.read(empty.session);
    expect(!r.ok && r.error.code).toBe('PreconditionFailed');
  });

  it('reads an absent file as empty and parses an existing one', async () => {
    const { fs, service, session } = await configured();
    expect(await service.allowedSigners.read(session)).toEqual({ ok: true, value: [] });
    await fs.mkdirp('/home/test/.config/git');
    await fs.writeFileAtomic(
      '/home/test/.config/git/allowed_signers',
      `# c\nada@example.com ${line(blob)}\n`,
    );
    const r = await service.allowedSigners.read(session);
    expect(r.ok && r.value.map((s) => s.principals)).toEqual([['ada@example.com']]);
  });

  it('adds creating the directory and file, idempotently, preserving unknown lines', async () => {
    const { fs, service, session } = await configured();
    const path = '/home/test/.config/git/allowed_signers';
    expect(await service.allowedSigners.add(session, ada, line(blob))).toEqual({
      ok: true,
      value: undefined,
    });
    const first = new TextDecoder().decode(fs.peek(path));
    expect(first).toBe(`ada@example.com namespaces="git" ${line(blob)}\n`);
    await service.allowedSigners.add(session, ada, line(blob));
    expect(new TextDecoder().decode(fs.peek(path))).toBe(first);

    await fs.writeFileAtomic(path, `# keep me\nweird line\n${first}`);
    await service.allowedSigners.add(
      session,
      { name: 'B', email: 'b@example.com' },
      line(blob2, ''),
    );
    const text = new TextDecoder().decode(fs.peek(path));
    expect(text.startsWith('# keep me\nweird line\n')).toBe(true);
    expect(text).toContain(`b@example.com namespaces="git" ssh-ed25519 ${blob2}\n`);
  });

  it('writes only when something changed', async () => {
    const { fs, service, session } = await configured();
    await service.allowedSigners.add(session, ada, line(blob));
    const before = fs.writes.length;
    await service.allowedSigners.add(session, ada, line(blob));
    await service.allowedSigners.remove(session, { name: 'x', email: 'absent@example.com' });
    expect(fs.writes.length).toBe(before);
  });

  it('removes by e-mail and keeps the rest of the file', async () => {
    const { fs, service, session } = await configured();
    const path = '/home/test/.config/git/allowed_signers';
    await service.allowedSigners.add(session, ada, line(blob));
    await service.allowedSigners.add(session, { name: 'B', email: 'b@example.com' }, line(blob2));
    expect(await service.allowedSigners.remove(session, ada)).toEqual({
      ok: true,
      value: undefined,
    });
    const text = new TextDecoder().decode(fs.peek(path));
    expect(text).not.toContain('ada@example.com');
    expect(text).toContain('b@example.com');
    await service.allowedSigners.remove(session, { name: 'B', email: 'b@example.com' });
    expect(new TextDecoder().decode(fs.peek(path))).toBe('');
  });

  it('removing from a missing file is a no-op', async () => {
    const { fs, service, session } = await configured();
    expect((await service.allowedSigners.remove(session, ada)).ok).toBe(true);
    expect(await fs.exists('/home/test/.config/git/allowed_signers')).toBe(false);
  });

  it('rejects bad keys and principals, and propagates I/O errors', async () => {
    const { fs, service, session } = await configured();
    const badKey = await service.allowedSigners.add(session, ada, 'nope');
    const badPrincipal = await service.allowedSigners.add(
      session,
      { name: 'x', email: 'a b' },
      line(blob),
    );
    const badRemove = await service.allowedSigners.remove(session, { name: 'x', email: '' });
    expect([badKey, badPrincipal, badRemove].map((r) => !r.ok && r.error.code)).toEqual([
      'InvalidArgument',
      'InvalidArgument',
      'InvalidArgument',
    ]);
    fs.failNext('readText', 'Io');
    const r = await service.allowedSigners.read(session);
    expect(!r.ok && r.error.code).toBe('Io');
    fs.failNext('mkdirp', 'Io');
    expect((await service.allowedSigners.add(session, ada, line(blob))).ok).toBe(false);
    fs.failNext('writeFileAtomic', 'Io');
    expect((await service.allowedSigners.add(session, ada, line(blob))).ok).toBe(false);
  });

  it('resolves ~, relative and Windows paths', async () => {
    const a = await configured('~/signers');
    await a.service.allowedSigners.add(a.session, ada, line(blob));
    expect(await a.fs.exists('/home/test/signers')).toBe(true);

    const b = await configured('rel/signers');
    await b.fs.mkdirp('/work/my repo');
    await b.service.allowedSigners.add(b.session, ada, line(blob));
    expect(await b.fs.exists('/work/my repo/rel/signers')).toBe(true);

    const env = new FakeEnv({ platform: 'win32' });
    const fs = new InMemoryFileSystem({ windows: true });
    const w = setup({ env, fs });
    w.config.seed('global', 'gpg.ssh.allowedSignersFile', '~\\my signers');
    await w.service.allowedSigners.add(w.session, ada, line(blob));
    expect(await fs.exists('C:\\Users\\test\\my signers')).toBe(true);
  });

  it('answers Cancelled for aborted signals', async () => {
    const { service, session } = await configured();
    const ac = new AbortController();
    ac.abort();
    const o = { signal: ac.signal };
    const rs = await Promise.all([
      service.allowedSigners.read(session, o),
      service.allowedSigners.add(session, ada, line(blob), o),
      service.allowedSigners.remove(session, ada, o),
    ]);
    expect(rs.map((r) => !r.ok && r.error.code)).toEqual(['Cancelled', 'Cancelled', 'Cancelled']);
  });
});
