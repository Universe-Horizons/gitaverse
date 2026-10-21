/** DTO mappers: shape, optional members, redaction, JSON conversion. */
import { describe, expect, it } from 'vitest';

import type { JournalEntry } from '@git-averse/application';
import { unsafeOid, unsafeRepoPath } from '@git-averse/domain';
import { secret } from '@git-averse/kernel';

import { localDto, redactedJson, toJson } from './dto.js';
import { localSchemas } from './schemas.js';

const entry: JournalEntry = {
  id: 'op-1',
  at: 1,
  type: 'submodule.add',
  params: { url: 'https://me:pa55word@example.com/r.git', path: 'lib' },
  description: { key: 'k', fallback: 'f', params: { n: 1 } },
  touches: ['refs'],
  snapshot: 's',
  result: { token: 'ghp_abcdefghijklmnopqrstuvwxyz0123456789', name: 'lib' },
  after: { head: { kind: 'branch', ref: 'refs/heads/main', oid: 'a'.repeat(40) }, refs: {} },
  status: 'done',
};

describe('toJson', () => {
  it('converts undefined to null at the top, drops it in objects, nulls it in arrays', () => {
    expect(toJson(undefined)).toBeNull();
    expect(toJson({ a: undefined, b: 1, c: [undefined, 2] })).toEqual({ b: 1, c: [null, 2] });
  });

  it('turns non-finite numbers and bigints into strings, drops functions and symbols', () => {
    expect(toJson({ a: Infinity, b: NaN, c: 10n, f: () => 1, s: Symbol('x') })).toEqual({
      a: 'Infinity',
      b: 'NaN',
      c: '10',
    });
  });

  it('cuts off absurd depth instead of overflowing the stack', () => {
    let deep: unknown = 'leaf';
    for (let i = 0; i < 100; i++) deep = { next: deep };
    const out = JSON.stringify(toJson(deep));
    expect(out).toContain('[Truncated]');
    expect(out.length).toBeLessThan(2000);
  });

  it('keeps unicode, empty containers and nulls', () => {
    expect(toJson({ s: 'ñ 日本語 😀', e: {}, a: [], n: null })).toEqual({
      s: 'ñ 日本語 😀',
      e: {},
      a: [],
      n: null,
    });
  });
});

describe('redactedJson', () => {
  it('removes registered secrets, URL credentials and credential-like keys', () => {
    const s = secret('registered-secret-value-42');
    const json = JSON.stringify(
      redactedJson({
        note: `use ${s} here`,
        url: 'https://u:p4ssw0rd@h.example/x',
        password: 'abc',
      }),
    );
    expect(json).not.toContain('registered-secret-value-42');
    expect(json).not.toContain('p4ssw0rd');
    expect(json).not.toContain('"abc"');
  });
});

describe('journalEntry', () => {
  it('maps and redacts parameters and results', () => {
    const d = localDto.journalEntry(entry);
    expect(JSON.stringify(d)).not.toContain('pa55word');
    expect(JSON.stringify(d)).not.toContain('ghp_abcdefghijklmnopqrstuvwxyz0123456789');
    expect(d).toMatchObject({
      id: 'op-1',
      type: 'submodule.add',
      status: 'done',
      undoable: true,
      snapshot: 's',
      description: { key: 'k', fallback: 'f', params: { n: 1 } },
    });
    expect(localSchemas.methods['undo.entries'].result.safeParse({ entries: [d] }).success).toBe(
      true,
    );
  });

  it('an entry without CAS data or snapshot is not undoable', () => {
    expect(localDto.journalEntry({ ...entry, after: null }).undoable).toBe(false);
    expect(localDto.journalEntry({ ...entry, snapshot: null }).undoable).toBe(false);
  });
});

describe('commandResult', () => {
  it('maps value, warnings and the journal entry id', () => {
    const d = localDto.commandResult({
      opId: 'op-9',
      value: unsafeOid('b'.repeat(40)),
      warnings: [
        {
          code: 'commit.amendPublished',
          message: { key: 'w', fallback: 'careful', params: { n: 2 } },
          details: { count: 2, ok: true, text: 't' },
        },
      ],
      journalEntryId: 'op-9',
    });
    expect(d).toEqual({
      opId: 'op-9',
      value: 'b'.repeat(40),
      warnings: [
        {
          code: 'commit.amendPublished',
          message: { key: 'w', fallback: 'careful', params: { n: 2 } },
          details: { count: 2, ok: true, text: 't' },
        },
      ],
      journalEntryId: 'op-9',
    });
  });

  it('omits the journal entry id for commands that were not journaled and nulls undefined values', () => {
    const d = localDto.commandResult({ opId: 'x', value: undefined, warnings: [] });
    expect(d).toEqual({ opId: 'x', value: null, warnings: [] });
    expect('journalEntryId' in d).toBe(false);
  });

  it('redacts the value', () => {
    const d = localDto.commandResult({
      opId: 'x',
      value: { url: 'https://u:topsecretpass@host/x.git' },
      warnings: [],
    });
    expect(JSON.stringify(d)).not.toContain('topsecretpass');
  });
});

describe('records', () => {
  it('hookInfo and hooksView', () => {
    const h = { name: 'pre-commit', path: '/r/.git/hooks/pre-commit', enabled: true };
    expect(localDto.hookInfo(h)).toEqual(h);
    expect(
      localDto.hooksView({ path: '/r/.git/hooks', configured: '.githooks', hooks: [h] }),
    ).toEqual({
      path: '/r/.git/hooks',
      configured: '.githooks',
      hooks: [h],
    });
  });

  it('signingStatus copies every field', () => {
    const d = localDto.signingStatus({
      format: 'ssh',
      signingKey: 'k',
      signCommits: true,
      signTags: false,
      program: null,
      allowedSignersFile: '/a',
      gpg: { available: false, version: null },
      problems: [{ code: 'gpgMissing', message: 'no gpg' }],
    });
    expect(d).toEqual({
      format: 'ssh',
      signingKey: 'k',
      signCommits: true,
      signTags: false,
      program: null,
      allowedSignersFile: '/a',
      gpg: { available: false, version: null },
      problems: [{ code: 'gpgMissing', message: 'no gpg' }],
    });
    expect(localSchemas.methods['signing.status'].result.safeParse(d).success).toBe(true);
  });

  it('gpgKey keeps optional expiry only when present', () => {
    const base = {
      keyId: 'K',
      fingerprint: 'F',
      userIds: ['u'],
      algorithm: 'ed25519',
      created: 1,
      canSign: true,
      validity: 'valid',
    } as const;
    expect('expires' in localDto.gpgKey(base)).toBe(false);
    expect(localDto.gpgKey({ ...base, expires: 5 }).expires).toBe(5);
  });

  it('allowedSigner and sshKey', () => {
    expect(
      localDto.allowedSigner({ principals: ['a@b'], keyType: 'ssh-ed25519', key: 'K', line: 3 }),
    ).toEqual({ principals: ['a@b'], keyType: 'ssh-ed25519', key: 'K', line: 3 });
    expect(
      localDto.allowedSigner({
        principals: ['a@b'],
        options: 'namespaces="git"',
        keyType: 't',
        key: 'K',
        comment: 'c',
        line: 1,
      }),
    ).toMatchObject({ options: 'namespaces="git"', comment: 'c' });
    expect(
      localDto.sshKey({
        path: '/p.pub',
        name: 'p',
        type: 't',
        key: 'K',
        comment: 'c',
        publicKey: 't K c',
      }),
    ).toEqual({ path: '/p.pub', name: 'p', type: 't', key: 'K', comment: 'c', publicKey: 't K c' });
  });

  it('worktree without optional members, with a lock without reason', () => {
    expect(
      localDto.worktree({
        path: unsafeRepoPath('/r'),
        isBare: true,
        isDetached: false,
        isMain: true,
        locked: {},
      }),
    ).toEqual({ path: '/r', isBare: true, isDetached: false, isMain: true, locked: {} });
  });

  it('signature copies state, signer and key only when present', () => {
    expect(localDto.signature({ state: 'none' })).toEqual({ state: 'none' });
    expect(localDto.signature({ state: 'good', signer: 'a', key: 'k' })).toEqual({
      state: 'good',
      signer: 'a',
      key: 'k',
    });
  });
});
