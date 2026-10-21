/**
 * Unit tests of the read-style methods of the group (lists, undo journal, signing, init) over
 * scripted ports and an in-memory repository.
 */
import { afterEach, describe, expect, it } from 'vitest';

import type { JournalEntry } from '@git-averse/application';
import {
  parseOid,
  unsafeRepoPath,
  unsafeRepoRelativePath,
  type Oid,
  type RefName,
} from '@git-averse/domain';
import { AppError, err, ok } from '@git-averse/kernel';
import type { HooksPort, SubmodulePort, WorktreePort } from '@git-averse/ports';
import { scenarioBuilder, scriptedPort } from '@git-averse/testing';

import { bootUnit, type UnitRig } from './__fixtures__/unit-rig.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

function oid(c: string): Oid {
  const r = parseOid(c.repeat(40));
  if (!r.ok) throw new Error('bad oid');
  return r.value;
}

function must<T>(r: { ok: true; value: T } | { ok: false; error: { code: string } }): T {
  if (!r.ok) throw new Error(`unexpected ${r.error.code}`);
  return r.value;
}

const entry = (over: Partial<JournalEntry> = {}): JournalEntry => ({
  id: 'op-1',
  at: 1_700_000_000_000,
  type: 'commit',
  params: { message: 'm' },
  description: { key: 'local.commit.describe', fallback: 'Commit' },
  touches: ['refs', 'index'],
  snapshot: 'snap-1',
  result: 'a'.repeat(40),
  after: { head: { kind: 'branch', ref: 'refs/heads/main', oid: 'a'.repeat(40) }, refs: {} },
  status: 'done',
  ...over,
});

describe('undo.*', () => {
  it('undo.entries maps the journal entries and redacts secrets in parameters and results', async () => {
    rig = await bootUnit();
    rig.journal.entries = [
      entry(),
      entry({
        id: 'op-2',
        type: 'submodule.add',
        params: {
          url: 'https://user:hunter2pass@example.com/lib.git',
          password: 'p4ss',
          path: 'lib',
        },
        result: {
          name: 'lib',
          url: 'https://user:hunter2pass@example.com/lib.git',
          token: 'tok-123',
        },
        status: 'undone',
      }),
      entry({ id: 'op-old', after: null, snapshot: null }),
    ];
    const { entries } = must(await rig.client.call('undo.entries', { repoId: rig.repoId }));
    expect(entries.map((e) => [e.id, e.status, e.undoable])).toEqual([
      ['op-1', 'done', true],
      ['op-2', 'undone', true],
      ['op-old', 'done', false],
    ]);
    const text = JSON.stringify(entries);
    expect(text).not.toContain('hunter2pass');
    expect(text).not.toContain('p4ss');
    expect(text).not.toContain('tok-123');
    expect(text).toContain('[REDACTED]');
    expect(entries[0]?.description).toEqual({ key: 'local.commit.describe', fallback: 'Commit' });
    expect(rig.journal.calls.map((c) => c.method)).toEqual(['load']);
  });

  it('undo.undo and undo.redo answer the entry in the command result', async () => {
    rig = await bootUnit();
    rig.journal.entries = [entry()];
    const undone = must(await rig.client.call('undo.undo', { repoId: rig.repoId }));
    expect(undone.opId).toBe('u1');
    expect(undone.value).toMatchObject({ id: 'op-1', type: 'commit', status: 'done' });
    const redone = must(await rig.client.call('undo.redo', { repoId: rig.repoId }));
    expect(redone.opId).toBe('r1');
    expect(rig.journal.calls.map((c) => c.method)).toEqual(['undo', 'redo']);
  });

  it('undo.prune passes the count and the days', async () => {
    rig = await bootUnit();
    must(await rig.client.call('undo.prune', { repoId: rig.repoId, count: 5, days: 30 }));
    must(await rig.client.call('undo.prune', { repoId: rig.repoId, count: 0 }));
    expect(rig.journal.calls.map((c) => c.args[1])).toEqual([{ count: 5, days: 30 }, { count: 0 }]);
  });

  it('rejects a negative or fractional count and a zero day limit at the boundary', async () => {
    rig = await bootUnit();
    for (const bad of [{ count: -1 }, { count: 1.5 }, { count: 1, days: 0 }]) {
      const r = await rig.client.call('undo.prune', { repoId: rig.repoId, ...bad });
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    }
    expect(rig.journal.calls).toEqual([]);
  });
});

describe('stash.list', () => {
  it('lists the entries newest first with their messages', async () => {
    rig = await bootUnit({
      data: scenarioBuilder({ path: '/repo' })
        .commit('a', { files: { 'a.txt': 'a\n' } })
        .stash({ message: 'one', files: { 'a.txt': 's1\n' } })
        .stash({ message: 'two', files: { 'a.txt': 's2\n' } })
        .build(),
    });
    const { stashes } = must(await rig.client.call('stash.list', { repoId: rig.repoId }));
    expect(stashes.map((s) => s.index)).toEqual([0, 1]);
    expect(stashes[0]?.message).toContain('two');
    expect(stashes[1]?.message).toContain('one');
  });
});

describe('worktree.list, submodule.list, hooks.list', () => {
  it("map the ports' records to DTOs", async () => {
    const worktree = scriptedPort<WorktreePort>('worktree');
    worktree.expectCall('list').returns(
      ok([
        {
          path: unsafeRepoPath('/repo'),
          head: oid('a'),
          branch: 'refs/heads/main' as RefName,
          isBare: false,
          isDetached: false,
          isMain: true,
        },
        {
          path: unsafeRepoPath('/wt/one'),
          isBare: false,
          isDetached: true,
          isMain: false,
          locked: { reason: 'busy' },
          prunable: {},
        },
      ]),
    );
    const submodule = scriptedPort<SubmodulePort>('submodule');
    submodule.expectCall('list').returns(
      ok([
        {
          name: 'lib',
          path: unsafeRepoRelativePath('vendor/lib'),
          url: 'https://user:s3cretpass@example.com/lib.git',
          head: oid('b'),
          state: 'initialized',
        },
      ]),
    );
    const hooks = scriptedPort<HooksPort>('hooks');
    hooks.expectCall('hooksPath').returns(ok('/repo/.git/hooks'));
    hooks
      .expectCall('list')
      .returns(ok([{ name: 'pre-commit', path: '/repo/.git/hooks/pre-commit', enabled: true }]));
    rig = await bootUnit({ write: { worktree, submodule, hooks } });

    const w = must(await rig.client.call('worktree.list', { repoId: rig.repoId })).worktrees;
    expect(w).toEqual([
      {
        path: '/repo',
        head: 'a'.repeat(40),
        branch: 'refs/heads/main',
        isBare: false,
        isDetached: false,
        isMain: true,
      },
      {
        path: '/wt/one',
        isBare: false,
        isDetached: true,
        isMain: false,
        locked: { reason: 'busy' },
        prunable: {},
      },
    ]);
    const s = must(await rig.client.call('submodule.list', { repoId: rig.repoId })).submodules;
    expect(s).toEqual([
      {
        name: 'lib',
        path: 'vendor/lib',
        url: 'https://[REDACTED]@example.com/lib.git',
        head: 'b'.repeat(40),
        state: 'initialized',
      },
    ]);
    const h = must(await rig.client.call('hooks.list', { repoId: rig.repoId }));
    expect(h).toEqual({
      path: '/repo/.git/hooks',
      configured: null,
      hooks: [{ name: 'pre-commit', path: '/repo/.git/hooks/pre-commit', enabled: true }],
    });
  });

  it('answer Unsupported when the engine lacks the port', async () => {
    rig = await bootUnit();
    for (const method of ['worktree.list', 'submodule.list', 'hooks.list'] as const) {
      const r = await rig.client.call(method, { repoId: rig.repoId });
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('Unsupported');
    }
  });

  it('port errors come back as typed error DTOs', async () => {
    const worktree = scriptedPort<WorktreePort>('worktree');
    worktree
      .expectCall('list')
      .returns(
        err(AppError.create({ code: 'GitFailed', message: { key: 'x', fallback: 'git failed' } })),
      );
    rig = await bootUnit({ write: { worktree } });
    const r = await rig.client.call('worktree.list', { repoId: rig.repoId });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('GitFailed');
  });
});

describe('commit.previewTrailers', () => {
  it('adds deduplicated Co-authored-by trailers and works without a repository', async () => {
    rig = await bootUnit();
    const r = must(
      await rig.client.call('commit.previewTrailers', {
        message: 'Subject\n\nBody',
        coAuthors: [
          { name: 'Ada', email: 'ada@example.com' },
          { name: 'Ada again', email: 'ADA@example.com' },
        ],
      }),
    );
    expect(r.message.match(/Co-authored-by:/g)).toHaveLength(1);
    expect(r.message.startsWith('Subject\n\nBody')).toBe(true);
  });

  it('returns the message unchanged without co-authors', async () => {
    rig = await bootUnit();
    const r = must(
      await rig.client.call('commit.previewTrailers', { message: 'Only subject', coAuthors: [] }),
    );
    expect(r.message.trim()).toBe('Only subject');
  });
});

describe('init.*', () => {
  it('init.templates lists sorted catalogue names', async () => {
    rig = await bootUnit();
    const t = must(await rig.client.call('init.templates', {}));
    expect([...t.gitignore]).toEqual([...t.gitignore].sort());
    expect(t.gitignore.length).toBeGreaterThan(3);
    expect(t.licences).toContain('MIT');
    expect(t.licences).toContain('BSD-2-Clause');
  });

  it('init.create maps the discovery error', async () => {
    rig = await bootUnit({
      discovery: {
        init: () =>
          Promise.resolve(
            err(AppError.create({ code: 'Io', message: { key: 'io', fallback: 'cannot create' } })),
          ),
      },
    });
    const r = await rig.client.call('init.create', { path: '/new/place' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Io');
  });

  it('init.create rejects an unknown template with InvalidArgument before creating anything', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('init.create', {
      path: '/new/place',
      gitignoreTemplates: ['NoSuchTemplate'],
    });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });

  it('init.create validates the options at the boundary', async () => {
    rig = await bootUnit();
    for (const bad of [
      { path: '' },
      { path: 'x\0y' },
      // Relative: would resolve against the core process's working directory.
      { path: 'relative/place' },
      { path: '/p', licence: { id: 'MIT', year: 1 } },
    ]) {
      const r = await rig.client.call('init.create', bad);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    }
  });
});

describe('signing.*', () => {
  it('status maps the service status', async () => {
    rig = await bootUnit();
    rig.gpg.expectCall('version').returns(ok('2.4.4')).persist();
    const s = must(await rig.client.call('signing.status', { repoId: rig.repoId }));
    expect(s.gpg).toEqual({ available: true, version: '2.4.4' });
    expect(s.format).toBe('openpgp');
  });

  it('listGpgKeys maps keys; a missing gpg is NotFound', async () => {
    rig = await bootUnit();
    rig.gpg.expectCall('listSecretKeys').returns(
      ok([
        {
          keyId: '0123456789ABCDEF',
          fingerprint: 'F'.repeat(40),
          userIds: ['Ada <ada@example.com>'],
          algorithm: 'ed25519',
          created: 1_700_000_000,
          expires: 1_800_000_000,
          canSign: true,
          validity: 'valid',
        },
      ]),
    );
    const keys = must(await rig.client.call('signing.listGpgKeys', {})).keys;
    expect(keys).toHaveLength(1);
    expect(keys[0]).toMatchObject({
      keyId: '0123456789ABCDEF',
      expires: 1_800_000_000,
      canSign: true,
    });

    rig.gpg
      .expectCall('listSecretKeys')
      .returns(
        err(AppError.create({ code: 'NotFound', message: { key: 'gpg', fallback: 'no gpg' } })),
      );
    const missing = await rig.client.call('signing.listGpgKeys', {});
    expect(missing.ok).toBe(false);
    if (!missing.ok) expect(missing.error.code).toBe('NotFound');
  });

  it('generateGpgKey passes the spec, wraps the passphrase as a secret and never echoes it', async () => {
    rig = await bootUnit();
    rig.gpg.expectCall('generateKey').returns(
      ok({
        keyId: '0123456789ABCDEF',
        fingerprint: 'F'.repeat(40),
        userIds: ['Ada <ada@example.com>'],
        algorithm: 'ed25519',
        created: 1_700_000_000,
        canSign: true,
        validity: 'valid',
      }),
    );
    const r = must(
      await rig.client.call('signing.generateGpgKey', {
        name: 'Ada',
        email: 'ada@example.com',
        algorithm: 'ed25519',
        expiresInDays: null,
        passphrase: 'correct horse battery staple',
      }),
    );
    expect(JSON.stringify(r)).not.toContain('correct horse');
    const [spec] = rig.gpg.callsTo('generateKey')[0] ?? [];
    expect(spec).toMatchObject({ name: 'Ada', email: 'ada@example.com', expiresInDays: null });
    expect(String((spec as { passphrase?: string }).passphrase)).toBe(
      'correct horse battery staple',
    );
  });

  it('listSshKeys answers an empty list when ~/.ssh does not exist', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('signing.listSshKeys', {});
    expect(r.ok).toBe(true);
    if (r.ok) expect(r.value.keys).toEqual([]);
  });

  it('signing.verify rejects a malformed object id at the boundary', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('signing.verify', { repoId: rig.repoId, oid: 'zzz' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });
});

describe('repository resolution', () => {
  it('every repository method answers NotFound for a closed repository', async () => {
    rig = await bootUnit();
    const repoId = 'cli:/not/open';
    const calls: Promise<{ ok: boolean; error?: { code: string } }>[] = [
      rig.client.call('undo.entries', { repoId }),
      rig.client.call('undo.undo', { repoId }),
      rig.client.call('stash.list', { repoId }),
      rig.client.call('hooks.list', { repoId }),
      rig.client.call('signing.status', { repoId }),
      rig.client.call('commit.template', { repoId }),
      rig.client.call('branch.create', { repoId, name: 'x' }),
    ];
    for (const r of await Promise.all(calls)) {
      expect(r.ok).toBe(false);
      expect(r.error?.code).toBe('NotFound');
    }
    expect(rig.executed).toEqual([]);
  });

  it('a malformed repository id is InvalidArgument', async () => {
    rig = await bootUnit();
    const r = await rig.client.call('stash.list', { repoId: '' });
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
  });
});
