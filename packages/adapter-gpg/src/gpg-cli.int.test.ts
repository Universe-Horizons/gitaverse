/**
 * Integration tests against a real gpg with a throwaway GNUPGHOME. Skipped when gpg is missing.
 */
import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { describe, expect, it, onTestFinished } from 'vitest';

import { secret } from '@git-averse/kernel';
import type { ProcessSpawnerPort } from '@git-averse/ports';
import { FakeEnv } from '@git-averse/testing';

import { RealSpawner } from './__fixtures__/real-spawner.js';
import { gpgPortContract } from './gpg-port.contract.js';

import { GpgCli } from './index.js';

const hasGpg = spawnSync('gpg', ['--version'], { stdio: 'ignore' }).status === 0;
const spawner = new RealSpawner();

interface Home {
  readonly dir: string;
  readonly env: FakeEnv;
  readonly gpg: GpgCli;
}

/** A fresh keyring in a short temp path (agent sockets have a ~100 character limit). */
async function makeHome(subdir = 'gh'): Promise<Home> {
  const base = await mkdtemp(join(tmpdir(), 'gpg-'));
  const dir = join(base, subdir);
  await mkdir(dir, { mode: 0o700 });
  const env = new FakeEnv({
    vars: { PATH: process.env['PATH'] ?? '/usr/bin:/bin', HOME: base },
  });
  onTestFinished(async () => {
    spawnSync('gpgconf', ['--homedir', dir, '--kill', 'all'], { stdio: 'ignore' });
    await rm(base, { recursive: true, force: true });
  });
  return { dir, env, gpg: new GpgCli(spawner, env, { homeDir: dir }) };
}

describe.skipIf(!hasGpg)('GpgCli with real gpg', () => {
  it('reports the installed version', async () => {
    const { gpg } = await makeHome();
    const v = await gpg.version();
    expect(v.ok && v.value).toMatch(/^\d+\.\d+(\.\d+)?/);
  });

  it('lists an empty keyring as an empty list', async () => {
    const { gpg } = await makeHome();
    const r = await gpg.listSecretKeys();
    expect(r).toEqual({ ok: true, value: [] });
  });

  it('generates and lists an ed25519 key (round trip)', async () => {
    const { gpg } = await makeHome();
    const made = await gpg.generateKey({
      name: 'Round Trip',
      email: 'round@example.org',
      comment: 'test',
    });
    expect(made.ok).toBe(true);
    if (!made.ok) return;
    expect(made.value).toMatchObject({
      userIds: ['Round Trip (test) <round@example.org>'],
      algorithm: 'ed25519',
      canSign: true,
      validity: 'valid',
    });
    expect(made.value.expires).toBeUndefined();
    const listed = await gpg.listSecretKeys();
    expect(listed).toEqual({ ok: true, value: [made.value] });
  });

  it('generates an expiring RSA key', async () => {
    const { gpg } = await makeHome();
    const made = await gpg.generateKey({
      name: 'Rsa User',
      email: 'rsa@example.org',
      algorithm: 'rsa3072',
      expiresInDays: 30,
    });
    expect(made.ok).toBe(true);
    if (!made.ok) return;
    expect(made.value.algorithm).toBe('rsa3072');
    expect(made.value.expires).toBeDefined();
    expect((made.value.expires ?? 0) - made.value.created).toBe(30 * 86400);
  }, 60_000);

  it('generates a passphrase-protected key without prompting', async () => {
    const { gpg } = await makeHome();
    const made = await gpg.generateKey({
      name: 'Protected',
      email: 'prot@example.org',
      passphrase: secret('s3cret pass:phrase%'),
    });
    expect(made.ok).toBe(true);
  });

  it('keeps unicode names and a keyring path with spaces', async () => {
    const { gpg } = await makeHome('key ring ñ');
    const made = await gpg.generateKey({ name: 'Álvaro Núñez 日本', email: 'a@example.org' });
    expect(made.ok).toBe(true);
    if (!made.ok) return;
    expect(made.value.userIds).toEqual(['Álvaro Núñez 日本 <a@example.org>']);
    const listed = await gpg.listSecretKeys();
    expect(listed.ok && listed.value[0]?.userIds).toEqual(['Álvaro Núñez 日本 <a@example.org>']);
  });

  it('lists several keys', async () => {
    const { gpg } = await makeHome();
    const a = await gpg.generateKey({ name: 'First Key', email: 'one@example.org' });
    const b = await gpg.generateKey({ name: 'Second Key', email: 'two@example.org' });
    expect(a.ok && b.ok).toBe(true);
    const listed = await gpg.listSecretKeys();
    expect(listed.ok && listed.value.map((k) => k.userIds[0])).toEqual(
      expect.arrayContaining(['First Key <one@example.org>', 'Second Key <two@example.org>']),
    );
    expect(listed.ok && listed.value).toHaveLength(2);
  });

  it('cancels a running generation', async () => {
    const { dir, env } = await makeHome();
    const ac = new AbortController();
    // Aborts as soon as gpg has been started: deterministic, no timer race with key generation.
    const abortOnSpawn: ProcessSpawnerPort = {
      spawn: (spec, o) => {
        const started = spawner.spawn(spec, o);
        if (started.ok) ac.abort();
        return started;
      },
    };
    const gpg = new GpgCli(abortOnSpawn, env, { homeDir: dir });
    const r = await gpg.generateKey(
      { name: 'Slow Key', email: 'slow@example.org', algorithm: 'rsa4096' },
      { signal: ac.signal },
    );
    expect(!r.ok && r.error.code).toBe('Cancelled');
    // The keyring must not contain a half-made key.
    const listed = await new GpgCli(spawner, env, { homeDir: dir }).listSecretKeys();
    expect(listed).toEqual({ ok: true, value: [] });
  }, 60_000);

  it('maps a nonexistent program to NotFound and version to null', async () => {
    const gpg = new GpgCli(spawner, new FakeEnv({ vars: { PATH: '/usr/bin' } }), {
      program: 'definitely-not-gpg-xyz',
    });
    const l = await gpg.listSecretKeys();
    expect(!l.ok && l.error.code).toBe('NotFound');
    expect(await gpg.version()).toEqual({ ok: true, value: null });
    const g = await gpg.generateKey({ name: 'No Gpg', email: 'n@example.org' });
    expect(!g.ok && g.error.code).toBe('NotFound');
  });

  it('fails with Io for a homeDir gpg cannot use', async () => {
    const gpg = new GpgCli(spawner, new FakeEnv({ vars: { PATH: process.env['PATH'] ?? '' } }), {
      homeDir: '/proc/definitely/not/writable',
    });
    const r = await gpg.generateKey({ name: 'Bad Home', email: 'bad@example.org' });
    expect(!r.ok && r.error.code).toBe('Io');
  });
});

gpgPortContract('real gpg', async () => {
  if (!hasGpg) return { port: new GpgCli(spawner, new FakeEnv()), available: false };
  const base = await mkdtemp(join(tmpdir(), 'gpg-'));
  const dir = join(base, 'gh');
  await mkdir(dir, { mode: 0o700 });
  const env = new FakeEnv({ vars: { PATH: process.env['PATH'] ?? '/usr/bin:/bin', HOME: base } });
  return {
    port: new GpgCli(spawner, env, { homeDir: dir }),
    available: true,
    dispose: async () => {
      spawnSync('gpgconf', ['--homedir', dir, '--kill', 'all'], { stdio: 'ignore' });
      await rm(base, { recursive: true, force: true });
    },
  };
});
