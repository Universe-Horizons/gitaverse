/**
 * End-to-end flows of the local group on real temporary repositories, through both transports:
 * stage, commit, undo and redo with the state compared as git sees it; discard of untracked
 * files and undo; hooks that decline; signing status; events with their operation ids.
 */
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { RepoFixture, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { ok } from '@git-averse/kernel';
import { eventually } from '@git-averse/testing';

import {
  bootLocal,
  must,
  transportKinds,
  type LocalRig,
  type TransportKind,
} from './__fixtures__/rig.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const rigs: LocalRig[] = [];
afterEach(async () => {
  for (const r of rigs.splice(0).reverse()) await r.dispose();
});

type Build = (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>;

async function boot(kind: TransportKind, build?: Build): Promise<LocalRig> {
  const base = RepoFixture.in(env).commit('a', {
    files: { 'README.md': 'hello\n', 'dir with space/ñ ü.txt': 'unicode\r\nline\r\n' },
  });
  const rig = await bootLocal(build === undefined ? base : build(base), kind);
  rigs.push(rig);
  return rig;
}

const kinds = Object.keys(transportKinds) as TransportKind[];

describe.each(kinds)('local group over %s', (kind) => {
  it('staging.stage then commit.create then undo.undo restores the state, redo reapplies it', async () => {
    const rig = await boot(kind);
    const { client, repoId, stack } = rig;
    await writeFile(join(stack.repo.path, 'README.md'), 'hello again\n');
    await writeFile(join(stack.repo.path, 'new file.txt'), 'new\n');
    const start = await stack.state();

    must(await client.call('staging.stage', { repoId, paths: ['README.md', 'new file.txt'] }));
    const staged = await stack.state();
    expect(staged.index).not.toEqual(start.index);

    const committed = must(
      await client.call('commit.create', {
        repoId,
        message: 'Second commit\n\nBody.',
        coAuthors: [{ name: 'Ada', email: 'ada@example.com' }],
      }),
    );
    expect(committed.value).toMatch(/^[0-9a-f]{40}$/);
    expect(committed.journalEntryId).toBe(committed.opId);
    const afterCommit = await stack.state();
    expect(afterCommit.head).not.toEqual(start.head);

    const entries = must(await client.call('undo.entries', { repoId })).entries;
    expect(entries.map((e) => e.type)).toEqual(['stage', 'commit']);
    expect(entries.every((e) => e.status === 'done' && e.undoable)).toBe(true);

    const undoneCommit = must(await client.call('undo.undo', { repoId }));
    expect((undoneCommit.value as { type: string }).type).toBe('commit');
    expect(await stack.state()).toEqual(staged);

    must(await client.call('undo.undo', { repoId }));
    expect(await stack.state()).toEqual(start);

    must(await client.call('undo.redo', { repoId }));
    expect(await stack.state()).toEqual(staged);
    must(await client.call('undo.redo', { repoId }));
    expect(await stack.state()).toEqual(afterCommit);

    const after = must(await client.call('undo.entries', { repoId })).entries;
    expect(after.map((e) => e.status)).toEqual(['done', 'done']);
  });

  it('staging.discard of untracked files is undoable', async () => {
    const rig = await boot(kind);
    const { client, repoId, stack } = rig;
    await writeFile(join(stack.repo.path, 'scratch.txt'), 'precious\n');
    await writeFile(join(stack.repo.path, 'README.md'), 'edited\n');
    const before = await stack.state();

    const r = must(
      await client.call('staging.discard', {
        repoId,
        target: { kind: 'paths', paths: 'all' },
        untracked: true,
      }),
    );
    expect(r.journalEntryId).toBeDefined();
    await expect(readFile(join(stack.repo.path, 'scratch.txt'), 'utf8')).rejects.toThrow();
    expect(await readFile(join(stack.repo.path, 'README.md'), 'utf8')).toBe('hello\n');

    must(await client.call('undo.undo', { repoId }));
    expect(await readFile(join(stack.repo.path, 'scratch.txt'), 'utf8')).toBe('precious\n');
    expect(await readFile(join(stack.repo.path, 'README.md'), 'utf8')).toBe('edited\n');
    expect(await stack.state()).toEqual(before);
  });

  it('a declining hook answers HookRejected with the hook output in the error DTO', async () => {
    const rig = await boot(kind, (b) =>
      b.hook('pre-commit', 'echo "lint failed: no semicolons" >&2', { exit: 1 }),
    );
    const { client, repoId, stack } = rig;
    await writeFile(join(stack.repo.path, 'README.md'), 'v2\n');
    must(await client.call('staging.stage', { repoId, paths: 'all' }));

    const r = await client.call('commit.create', { repoId, message: 'blocked' });
    expect(r.ok).toBe(false);
    if (r.ok) return;
    expect(r.error.code).toBe('HookRejected');
    expect(JSON.stringify(r.error.details)).toContain('lint failed: no semicolons');

    await eventually(() => rig.events.some((e) => e.name === 'op.finished'));
    const outputs = rig.events.filter((e) => e.name === 'op.output');
    expect(JSON.stringify(outputs)).toContain('lint failed');
    const finished = rig.events.filter((e) => e.name === 'op.finished').pop();
    expect((finished?.payload as { result: string; error?: { code: string } }).result).toBe(
      'error',
    );
    expect((finished?.payload as { error?: { code: string } }).error?.code).toBe('HookRejected');
  });

  it('events carry the opId of the request (its correlation id) in order', async () => {
    const rig = await boot(kind);
    const { client, repoId, stack } = rig;
    await writeFile(join(stack.repo.path, 'README.md'), 'changed\n');
    const r = must(
      await client.call(
        'staging.stage',
        { repoId, paths: ['README.md'] },
        { correlationId: 'op-mine-1' },
      ),
    );
    expect(r.opId).toBe('op-mine-1');
    await eventually(() => rig.events.filter((e) => e.name === 'journal.changed').length > 0);
    const names = rig.events
      .filter((e) => (e.payload as { opId?: string }).opId === 'op-mine-1')
      .map((e) => e.name);
    expect(names[0]).toBe('op.started');
    expect(names.at(-1)).toBe('op.finished');
    const journal = rig.events.find((e) => e.name === 'journal.changed');
    expect((journal?.payload as { repoId: string }).repoId).toBe(repoId);
  });

  it('signing.configure is journaled and undoable; signing.status follows the config', async () => {
    const rig = await boot(kind);
    const { client, repoId, gpg, stack } = rig;
    gpg.expectCall('version').returns(ok('2.4.4')).persist();
    gpg.expectCall('listSecretKeys').returns(ok([])).persist();

    const before = must(await client.call('signing.status', { repoId }));
    expect(before.signingKey).toBeNull();
    expect(before.gpg).toEqual({ available: true, version: '2.4.4' });
    expect(before.signCommits).toBe(false);

    const configured = must(
      await client.call('signing.configure', {
        repoId,
        format: 'openpgp',
        key: '0123456789ABCDEF',
        signCommits: true,
        signTags: false,
        scope: 'local',
      }),
    );
    expect(configured.journalEntryId).toBeDefined();
    const after = must(await client.call('signing.status', { repoId }));
    expect(after.signingKey).toBe('0123456789ABCDEF');
    expect(after.signCommits).toBe(true);
    expect(after.problems.map((p) => p.code)).toContain('keyNotInKeyring');
    expect(
      new TextDecoder().decode(
        (await stack.repo.git(['config', '--local', 'commit.gpgsign'])).stdout,
      ),
    ).toBe('true\n');

    must(await client.call('undo.undo', { repoId }));
    const undone = must(await client.call('signing.status', { repoId }));
    expect(undone.signingKey).toBeNull();
    expect(undone.signCommits).toBe(false);
  });

  it('signing.listSshKeys lists the public keys of the home directory', async () => {
    const rig = await boot(kind);
    const { client, homeDir } = rig;
    expect(must(await client.call('signing.listSshKeys', {})).keys).toEqual([]);
    const sshDir = join(homeDir, '.ssh');
    await mkdir(sshDir, { recursive: true });
    const key = 'AAAAC3NzaC1lZDI1NTE5AAAAIGxqRQ4m2yoXy2x6ZkHfZlmBqEv3dVXx8gkGQ7v0hP2u';
    await writeFile(join(sshDir, 'id_ed25519.pub'), `ssh-ed25519 ${key} ada@example.com\n`);
    await writeFile(join(sshDir, 'id_ed25519'), 'PRIVATE KEY MATERIAL\n');
    const keys = must(await client.call('signing.listSshKeys', {})).keys;
    expect(keys.map((k) => [k.name, k.type, k.key, k.comment])).toEqual([
      ['id_ed25519', 'ssh-ed25519', key, 'ada@example.com'],
    ]);
    expect(JSON.stringify(keys)).not.toContain('PRIVATE KEY');
  });

  it('signing.signers.list is PreconditionFailed until an allowed signers file is configured', async () => {
    const rig = await boot(kind);
    const { client, repoId } = rig;
    const signers = await client.call('signing.signers.list', { repoId });
    expect(signers.ok).toBe(false);
    if (!signers.ok) expect(signers.error.code).toBe('PreconditionFailed');
  });

  it('an unknown repository id is NotFound', async () => {
    const rig = await boot(kind);
    const r = await rig.client.call('staging.stage', { repoId: 'does-not-exist', paths: 'all' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('NotFound');
  });
});
