import { describe, expect, it } from 'vitest';

import { RecordingLogger } from '@git-averse/testing';

import type { CommandContext, RepoSnapshot } from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import { FakeConfig, sessionOf } from './__fixtures__/fake-config.js';
import {
  presetEntries,
  signingConfigureHandler as handler,
  signingHandlers,
  signingKeys,
} from './configure.js';
import type { SigningConfig, SigningConfigureOutcome } from './types.js';

const cfg: SigningConfig = {
  format: 'openpgp',
  key: 'ABCDEF0123456789',
  signCommits: true,
  signTags: true,
  scope: 'local',
};
const snap = {} as RepoSnapshot;

function ctxOf(config: FakeConfig, signal = new AbortController().signal): CommandContext {
  const session = sessionOf({ config });
  return {
    session: session as RepositorySession,
    // The handler only uses `engine.config`.
    engine: session.engine as CommandContext['engine'],
    signal,
    output: () => undefined,
    progress: () => undefined,
    logger: new RecordingLogger(),
  };
}

async function entries(config: FakeConfig): Promise<string> {
  const r = await config.list();
  if (!r.ok) throw new Error(r.error.code);
  return JSON.stringify(r.value);
}

async function run(config: FakeConfig, p: SigningConfig): Promise<SigningConfigureOutcome> {
  const r = await handler.execute(ctxOf(config), p);
  if (!r.ok) throw new Error(r.error.code);
  return r.value;
}

describe('signing.configure handler metadata', () => {
  it('is registered as the only signing handler', () => {
    expect(signingHandlers).toEqual([handler]);
    expect(handler).toMatchObject({
      type: 'signing.configure',
      kind: 'local',
      undoable: true,
      cancellable: 'queued-only',
      allowDuringOperation: true,
    });
  });

  it('describes, touches config, snapshots no refs and discards nothing', () => {
    expect(handler.describe(cfg)).toMatchObject({
      key: 'signing.configure.describe',
      params: { format: 'openpgp', scope: 'local' },
    });
    expect(handler.describe({ ...cfg, format: 'ssh', scope: 'global' }).fallback).toBe(
      'Configure SSH signing (global)',
    );
    expect(handler.touches(cfg)).toEqual(['config']);
    expect(handler.refsTouched(cfg)).toEqual([]);
    expect(handler.discardsWorktree(cfg)).toBe(false);
  });

  it('has no preconditions beyond the schema', async () => {
    expect(await handler.preconditions(ctxOf(new FakeConfig()), cfg)).toEqual({
      ok: true,
      value: [],
    });
  });

  it('validates params and strips unknown fields', () => {
    const parsed = handler.schema.safeParse({ ...cfg, extra: 1 });
    expect(parsed.success && parsed.data).toEqual(cfg);
    expect(handler.schema.safeParse({ ...cfg, key: '' }).success).toBe(false);
    expect(handler.schema.safeParse({}).success).toBe(false);
  });
});

describe('presetEntries', () => {
  it('uses the program key of the format and only writes allowedSignersFile for ssh', () => {
    expect(
      presetEntries({ ...cfg, program: 'p', allowedSignersFile: 'f' }).map(([k]) => k),
    ).toEqual([
      signingKeys.format,
      signingKeys.signingKey,
      signingKeys.gpgProgram,
      signingKeys.commitSign,
      signingKeys.tagSign,
    ]);
    expect(
      presetEntries({ ...cfg, format: 'ssh', program: 'p', allowedSignersFile: 'f' }).map(
        ([k]) => k,
      ),
    ).toEqual([
      signingKeys.format,
      signingKeys.signingKey,
      signingKeys.sshProgram,
      signingKeys.allowedSigners,
      signingKeys.commitSign,
      signingKeys.tagSign,
    ]);
  });

  it('prefixes literal ssh keys of every type but not paths or openpgp ids', () => {
    const key = (format: 'ssh' | 'openpgp', k: string) =>
      presetEntries({ ...cfg, format, key: k })[1]?.[1];
    expect(key('ssh', 'ssh-ed25519 AAAA')).toBe('key::ssh-ed25519 AAAA');
    expect(key('ssh', 'ecdsa-sha2-nistp256 AAAA')).toBe('key::ecdsa-sha2-nistp256 AAAA');
    expect(key('ssh', 'sk-ssh-ed25519@openssh.com AAAA')).toBe(
      'key::sk-ssh-ed25519@openssh.com AAAA',
    );
    expect(key('ssh', '~/.ssh/id.pub')).toBe('~/.ssh/id.pub');
    expect(key('ssh', 'ssh-keys/id_ed25519.pub')).toBe('ssh-keys/id_ed25519.pub');
    expect(key('ssh', 'key::ssh-ed25519 AAAA')).toBe('key::ssh-ed25519 AAAA');
    expect(key('openpgp', 'ssh-like-id')).toBe('ssh-like-id');
    expect(key('openpgp', 'ssh-ed25519 AAAA')).toBe('ssh-ed25519 AAAA');
  });
});

describe('signing.configure undo and redo', () => {
  it('records previous values (null when unset) only for the target scope', async () => {
    const config = new FakeConfig()
      .seed('global', 'user.signingkey', 'GLOBALKEY')
      .seed('local', 'commit.gpgsign', 'false');
    const out = await run(config, cfg);
    expect(out.scope).toBe('local');
    expect(out.previous).toEqual({
      'gpg.format': null,
      'user.signingkey': null,
      'commit.gpgsign': 'false',
      'tag.gpgsign': null,
    });
    expect(out.written).toEqual({
      'gpg.format': 'openpgp',
      'user.signingkey': 'ABCDEF0123456789',
      'commit.gpgsign': 'true',
      'tag.gpgsign': 'true',
    });
  });

  it('undo restores previous values, unsetting keys that did not exist', async () => {
    const config = new FakeConfig()
      .seed('local', 'user.signingkey', 'OLDKEY')
      .seed('local', 'commit.gpgsign', 'false')
      .seed('global', 'gpg.format', 'ssh');
    const before = await entries(config);
    const out = await run(config, cfg);
    const u = await handler.undo?.(ctxOf(config), cfg, snap, out);
    expect(u).toEqual({ ok: true, value: undefined });
    expect(await entries(config)).toBe(before);
    expect(config.value('local', 'user.signingkey')).toBe('OLDKEY');
    expect(config.value('local', 'gpg.format')).toBeNull();
    expect(config.value('global', 'gpg.format')).toBe('ssh');
  });

  it('undo of a global preset leaves the local scope alone', async () => {
    const config = new FakeConfig().seed('local', 'user.signingkey', 'LOCALKEY');
    const p = { ...cfg, scope: 'global' as const };
    const out = await run(config, p);
    await handler.undo?.(ctxOf(config), p, snap, out);
    expect(config.value('global', 'user.signingkey')).toBeNull();
    expect(config.value('local', 'user.signingkey')).toBe('LOCALKEY');
  });

  it('undo refuses with UndoConflict when a key changed since, restoring nothing', async () => {
    const config = new FakeConfig();
    const out = await run(config, cfg);
    config.seed('local', 'user.signingkey', 'CHANGED-BY-USER');
    config.log.length = 0;
    const u = await handler.undo?.(ctxOf(config), cfg, snap, out);
    expect(u?.ok === false && u.error.code).toBe('UndoConflict');
    expect(config.log).toEqual([]);
    expect(config.value('local', 'user.signingkey')).toBe('CHANGED-BY-USER');
  });

  it('redo re-applies after an undo, and refuses when the previous state moved', async () => {
    const config = new FakeConfig();
    const out = await run(config, cfg);
    await handler.undo?.(ctxOf(config), cfg, snap, out);
    const redo = await handler.redo?.(ctxOf(config), cfg, snap, out);
    expect(redo?.ok && redo.value.written).toEqual(out.written);
    expect(config.value('local', 'user.signingkey')).toBe('ABCDEF0123456789');

    await handler.undo?.(ctxOf(config), cfg, snap, out);
    config.seed('local', 'tag.gpgsign', 'surprise');
    const refused = await handler.redo?.(ctxOf(config), cfg, snap, out);
    expect(refused?.ok === false && refused.error.code).toBe('UndoConflict');
  });

  it('undo propagates a write failure', async () => {
    const config = new FakeConfig();
    const out = await run(config, cfg);
    config.failMutation = 5; // 4 writes happened; the next mutation index is 5
    const u = await handler.undo?.(ctxOf(config), cfg, snap, out);
    expect(u?.ok === false && u.error.code).toBe('Io');
  });

  it('execute answers Cancelled for an aborted signal and writes nothing', async () => {
    const config = new FakeConfig();
    const ac = new AbortController();
    ac.abort();
    const r = await handler.execute(ctxOf(config, ac.signal), cfg);
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(config.log).toEqual([]);
  });

  it('matches config keys case-insensitively when reading previous values', async () => {
    const config = new FakeConfig().seed('local', 'USER.SigningKey', 'MIXED');
    const out = await run(config, cfg);
    expect(out.previous['user.signingkey']).toBe('MIXED');
  });
});
