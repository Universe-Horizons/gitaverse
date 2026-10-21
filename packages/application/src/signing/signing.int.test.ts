/**
 * Integration tests of the signing service on real temporary repositories (isolated git
 * environment), with real gpg (temporary GNUPGHOME inside the isolated HOME) and ssh-keygen.
 */
import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterEach, describe, expect, it } from 'vitest';

import {
  createTestSession,
  nodeFileSystem,
  type TestSession,
} from '@git-averse/application-testing';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  removeWithRetry,
  skipUnlessTool,
  type Repo,
} from '@git-averse/git-fixtures';
import type { ClockPort } from '@git-averse/ports';
import { FakeEnv } from '@git-averse/testing';

import { FileDocumentStore } from '../commands/__fixtures__/file-store.js';
import { UndoBackupStrategy } from '../commands/backup.js';
import { CommandExecutor } from '../commands/executor.js';
import { UndoJournal } from '../commands/journal.js';
import { CommandRegistry } from '../commands/registry.js';
import { SnapshotStore } from '../commands/snapshot-store.js';

import { shellGpg, signingEngine } from './__fixtures__/real-engine.js';
import { signingHandlers } from './configure.js';
import { SigningService } from './service.js';

const realClock: ClockPort = {
  now: () => Date.now(),
  monotonic: () => performance.now(),
  setTimeout: (fn, ms) => {
    const t = setTimeout(fn, ms);
    return {
      release: () => {
        clearTimeout(t);
      },
    };
  },
  setInterval: (fn, ms) => {
    const t = setInterval(fn, ms);
    return {
      release: () => {
        clearInterval(t);
      },
    };
  },
};

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

interface Rig {
  readonly repo: Repo;
  readonly session: TestSession;
  readonly service: SigningService;
  readonly gpg: ReturnType<typeof shellGpg>;
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  readonly env: FakeEnv;
}

// One isolated environment (HOME, keyring, ~/.ssh, global config) per test.
async function open(): Promise<Rig> {
  const isolated = await makeIsolatedGitEnv();
  const repo = await RepoFixture.in(isolated)
    .commit('a', { files: { 'README.md': 'hello\n' } })
    .build();
  // The author/committer identity is the principal of SSH signatures.
  await repo.git(['config', 'user.name', 'Ada Tester']);
  await repo.git(['config', 'user.email', 'ada@example.com']);
  const storeDir = await mkdtemp(join(tmpdir(), 'git-averse-signing-'));
  const session = await createTestSession({ engine: signingEngine(repo), repo });
  const registry = new CommandRegistry();
  for (const h of signingHandlers) registry.register(h);
  const journal = new UndoJournal(new FileDocumentStore(storeDir), realClock, nodeFileSystem);
  const executor = new CommandExecutor({
    registry,
    journal,
    snapshots: new SnapshotStore(realClock, { backup: new UndoBackupStrategy(nodeFileSystem) }),
    clock: realClock,
    logger: session.logger,
    metrics: session.metrics,
    fs: nodeFileSystem,
  });
  const gpg = shellGpg(repo);
  const home = repo.env['HOME'] ?? '';
  const env = new FakeEnv({ homeDir: home, vars: { HOME: home } });
  const service = new SigningService({ gpg, fs: nodeFileSystem, env, executor });
  cleanups.push(async () => {
    gpg.stop();
    await session.dispose();
    await repo.dispose();
    await removeWithRetry(storeDir);
    await isolated.dispose();
  });
  return { repo, session, service, gpg, executor, journal, env };
}

async function git(repo: Repo, ...args: string[]): Promise<string> {
  const r = await repo.git(args, { expectFail: true });
  return new TextDecoder().decode(r.stdout).trim();
}

async function commitEmpty(rig: Rig, message: string) {
  const c = rig.session.engine.commit;
  if (c === undefined) throw new Error('no commit port');
  const r = await c.commit(rig.session.info, { message, allowEmpty: true });
  if (!r.ok) throw new Error(`commit failed: ${JSON.stringify(r.error.message)}`);
  return r.value;
}

describe('signing with real gpg', () => {
  it('generates a key, configures signing, commits through the engine and verifies good', async () => {
    skipUnlessTool('gpg');
    const rig = await open();
    const key = await rig.service.generateGpgKey({ name: 'Ada Tester', email: 'ada@example.com' });
    expect(key.ok).toBe(true);
    if (!key.ok) return;
    const listed = await rig.service.listGpgKeys();
    expect(listed.ok && listed.value.map((k) => k.keyId)).toEqual([key.value.keyId]);

    const configured = await rig.service.configure(rig.session, {
      format: 'openpgp',
      key: key.value.keyId,
      signCommits: true,
      signTags: false,
      scope: 'local',
    });
    expect(configured.ok).toBe(true);
    expect(await git(rig.repo, 'config', '--local', 'user.signingkey')).toBe(key.value.keyId);
    expect(await git(rig.repo, 'config', '--local', 'commit.gpgsign')).toBe('true');
    expect(await git(rig.repo, 'config', '--local', 'tag.gpgsign')).toBe('false');

    const status = await rig.service.status(rig.session);
    expect(status.ok && status.value).toMatchObject({
      format: 'openpgp',
      signCommits: true,
      problems: [],
      gpg: { available: true },
    });

    const oid = await commitEmpty(rig, 'signed commit');
    const verdict = await rig.service.verify(rig.session, oid);
    expect(verdict.ok && verdict.value.state).toBe('good');
    expect(verdict.ok && verdict.value.signer).toContain('ada@example.com');
  });

  it('reports none for an unsigned commit, bad key problems in status, and undoes the preset', async () => {
    skipUnlessTool('gpg');
    const rig = await open();
    const unsigned = await commitEmpty(rig, 'plain');
    const v = await rig.service.verify(rig.session, unsigned);
    expect(v.ok && v.value.state).toBe('none');

    const r = await rig.service.configure(rig.session, {
      format: 'openpgp',
      key: 'DEADBEEFDEADBEEF',
      signCommits: true,
      signTags: true,
      scope: 'local',
    });
    expect(r.ok && r.value.journalEntryId).toBeDefined();
    const status = await rig.service.status(rig.session);
    expect(status.ok && status.value.problems.map((p) => p.code)).toEqual(['keyNotInKeyring']);

    const undone = await rig.journal.undo(rig.session, rig.executor);
    expect(undone.ok).toBe(true);
    expect(
      await git(
        rig.repo,
        'config',
        '--local',
        '--get-regexp',
        '^(user.signingkey|gpg.format|commit.gpgsign|tag.gpgsign)$',
      ),
    ).toBe('');
    const redone = await rig.journal.redo(rig.session, rig.executor);
    expect(redone.ok).toBe(true);
    expect(await git(rig.repo, 'config', '--local', 'user.signingkey')).toBe('DEADBEEFDEADBEEF');
  });

  it('undo restores previously set values and refuses after a manual change', async () => {
    const rig = await open();
    await git(rig.repo, 'config', '--local', 'user.signingkey', 'OLDKEY');
    await git(rig.repo, 'config', '--local', 'commit.gpgsign', 'false');
    const cfg = {
      format: 'openpgp',
      key: 'NEWKEY01',
      signCommits: true,
      signTags: false,
      scope: 'local',
    } as const;
    expect((await rig.service.configure(rig.session, cfg)).ok).toBe(true);
    expect((await rig.journal.undo(rig.session, rig.executor)).ok).toBe(true);
    expect(await git(rig.repo, 'config', '--local', 'user.signingkey')).toBe('OLDKEY');
    expect(await git(rig.repo, 'config', '--local', 'commit.gpgsign')).toBe('false');
    expect(await git(rig.repo, 'config', '--local', '--get-all', 'gpg.format')).toBe('');

    expect((await rig.journal.redo(rig.session, rig.executor)).ok).toBe(true);
    await git(rig.repo, 'config', '--local', 'user.signingkey', 'MANUAL');
    const refused = await rig.journal.undo(rig.session, rig.executor);
    expect(!refused.ok && refused.error.code).toBe('UndoConflict');
    expect(await git(rig.repo, 'config', '--local', 'user.signingkey')).toBe('MANUAL');
  });

  it('writes global scope into the isolated global config only', async () => {
    const rig = await open();
    const r = await rig.service.configure(rig.session, {
      format: 'openpgp',
      key: 'GLOBALKEY1',
      program: 'gpg',
      signCommits: false,
      signTags: false,
      scope: 'global',
    });
    expect(r.ok).toBe(true);
    expect(await git(rig.repo, 'config', '--global', 'user.signingkey')).toBe('GLOBALKEY1');
    expect(await git(rig.repo, 'config', '--global', 'gpg.program')).toBe('gpg');
    expect(await git(rig.repo, 'config', '--local', '--get-all', 'user.signingkey')).toBe('');
    const status = await rig.service.status(rig.session);
    expect(status.ok && status.value).toMatchObject({ signingKey: 'GLOBALKEY1', program: 'gpg' });
  });

  it('answers invalid params through the pipeline without touching config', async () => {
    const rig = await open();
    const r = await rig.service.configure(rig.session, {
      format: 'openpgp',
      key: '',
      signCommits: true,
      signTags: true,
      scope: 'local',
    });
    expect(!r.ok && r.error.code).toBe('InvalidArgument');
    expect(await git(rig.repo, 'config', '--local', '--get-all', 'user.signingkey')).toBe('');
  });
});

// `skipUnlessTool('ssh-keygen')` cannot be used: ssh-keygen has no `--version` (exits 1), so
// the fixtures package would always report it as missing. Probing for the binary suffices.
const hasSshKeygen = spawnSync('ssh-keygen', ['-?'], { stdio: 'ignore' }).error === undefined;

describe.skipIf(!hasSshKeygen)('SSH signing with ssh-keygen', () => {
  async function sshKey(rig: Rig): Promise<string> {
    const dir = join(rig.env.homeDir, '.ssh');
    await mkdir(dir, { recursive: true, mode: 0o700 });
    const file = join(dir, 'id_ed25519');
    const r = spawnSync('ssh-keygen', [
      '-q',
      '-t',
      'ed25519',
      '-N',
      '',
      '-C',
      'ada@host',
      '-f',
      file,
    ]);
    expect(r.status).toBe(0);
    return file;
  }

  it('lists the key, configures ssh signing, adds the signer and verifies good', async () => {
    const rig = await open();
    const file = await sshKey(rig);
    const keys = await rig.service.listSshKeys();
    expect(keys.ok && keys.value.map((k) => k.name)).toEqual(['id_ed25519']);
    if (!keys.ok) return;
    const key = keys.value[0];
    expect(key?.type).toBe('ssh-ed25519');

    const r = await rig.service.configure(rig.session, {
      format: 'ssh',
      key: `${file}.pub`,
      signCommits: true,
      signTags: true,
      scope: 'local',
    });
    expect(r.ok).toBe(true);
    const signersFile = join(rig.repo.commonDir, 'allowed_signers');
    expect(await git(rig.repo, 'config', '--local', 'gpg.ssh.allowedSignersFile')).toBe(
      signersFile,
    );
    expect(await readFile(signersFile, 'utf8')).toBe('');

    const status = await rig.service.status(rig.session);
    expect(status.ok && status.value.problems).toEqual([]);

    const ada = { name: 'Ada Tester', email: 'ada@example.com' };
    expect((await rig.service.allowedSigners.add(rig.session, ada, key?.publicKey ?? '')).ok).toBe(
      true,
    );
    const signers = await rig.service.allowedSigners.read(rig.session);
    expect(signers.ok && signers.value.map((s) => s.principals)).toEqual([['ada@example.com']]);

    const oid = await commitEmpty(rig, 'ssh signed');
    const good = await rig.service.verify(rig.session, oid);
    expect(good.ok && good.value.state).toBe('good');

    // Removing the signer makes the same commit unverifiable.
    expect((await rig.service.allowedSigners.remove(rig.session, ada)).ok).toBe(true);
    expect(await readFile(signersFile, 'utf8')).toBe('');
    const after = await rig.service.verify(rig.session, oid);
    expect(after.ok && after.value.state).not.toBe('good');
    expect(after.ok && after.value.state).not.toBe('none');
  });

  it('accepts a literal public key as signing key', async () => {
    const rig = await open();
    await sshKey(rig);
    const keys = await rig.service.listSshKeys();
    if (!keys.ok || keys.value[0] === undefined) throw new Error('no key');
    const r = await rig.service.configure(rig.session, {
      format: 'ssh',
      key: keys.value[0].publicKey,
      signCommits: true,
      signTags: false,
      scope: 'local',
    });
    expect(r.ok).toBe(true);
    expect(await git(rig.repo, 'config', '--local', 'user.signingkey')).toMatch(
      /^key::ssh-ed25519 /,
    );
  });

  it('keeps hand-written lines of an existing allowed signers file', async () => {
    const rig = await open();
    await sshKey(rig);
    const path = join(rig.repo.commonDir, 'signers with space');
    await git(rig.repo, 'config', '--local', 'gpg.ssh.allowedSignersFile', path);
    const { writeFile } = await import('node:fs/promises');
    await writeFile(
      path,
      '# team keys\r\nother@example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOther\r\n',
    );
    const keys = await rig.service.listSshKeys();
    if (!keys.ok || keys.value[0] === undefined) throw new Error('no key');
    await rig.service.allowedSigners.add(
      rig.session,
      { name: 'A', email: 'ada@example.com' },
      keys.value[0].publicKey,
    );
    const text = await readFile(path, 'utf8');
    expect(text.startsWith('# team keys\r\nother@example.com')).toBe(true);
    expect(text.split('\r\n')).toHaveLength(4);
  });
});
