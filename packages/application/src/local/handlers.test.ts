/**
 * Every local handler's static contract: one handler per command kind, its category,
 * cancellation class, `describe`, `touches`, `refsTouched`, `discardsWorktree`, its undo
 * guarantees row, and its parameter schema (valid samples pass with defaults, invalid ones fail).
 */
import { describe, expect, it } from 'vitest';

import { changeAreas } from '@git-averse/domain';
import { InMemoryFileSystem } from '@git-averse/testing';

import {
  CommandRegistry,
  commandKinds,
  undoGuarantees,
  type CommandHandler,
  type CommandKind,
} from '../commands/index.js';

import { localCommandKinds, localHandlers } from './handlers/index.js';

const handlers = localHandlers({ fs: new InMemoryFileSystem() });
const byKind = new Map(handlers.map((h) => [h.type, h]));

function handler(kind: CommandKind): CommandHandler {
  const h = byKind.get(kind);
  if (h === undefined) throw new Error(`no handler for ${kind}`);
  return h;
}

const oid = 'a'.repeat(40);
const sel = { path: 'src/a.ts', hunks: [{ index: 0, lines: [1, 2] }] };

/** A valid sample and invalid variants per kind. */
const samples: Record<string, { readonly valid: unknown; readonly invalid: readonly unknown[] }> = {
  stage: {
    valid: { paths: ['a.txt', 'dir/'] },
    invalid: [{ paths: [] }, { paths: ['../x'] }, { paths: ['/abs'] }, {}],
  },
  unstage: { valid: { paths: 'all' }, invalid: [{ paths: 'some' }, { paths: ['a\0b'] }] },
  stageHunks: {
    valid: { selection: sel },
    invalid: [
      { selection: { path: 'a', hunks: [] } },
      { selection: { path: 'a', hunks: [{ index: -1 }] } },
    ],
  },
  unstageHunks: {
    valid: { selection: sel, context: 0 },
    invalid: [{ selection: sel, context: -1 }],
  },
  applyPatch: {
    valid: { patch: 'diff --git a/x b/x\n' },
    invalid: [{ patch: '' }, { patch: 'p', index: false, worktree: false }],
  },
  discard: {
    valid: { target: { kind: 'paths', paths: ['a.txt'] }, untracked: true, ignored: true },
    invalid: [{ target: { kind: 'nope' } }, { target: { kind: 'paths', paths: [] } }],
  },
  clean: { valid: {}, invalid: [{ paths: [] }] },
  revertHunkFromCommit: {
    valid: { oid, selection: sel },
    invalid: [{ oid: 'zz', selection: sel }],
  },
  restoreFromCommit: {
    valid: { oid: oid.toUpperCase(), paths: ['a.txt'] },
    invalid: [{ oid, paths: [] }],
  },
  commit: {
    valid: { message: 'Subject\n\nBody', coAuthors: [{ name: 'A', email: 'a@x' }] },
    invalid: [
      { message: '   ' },
      { message: 'nul\0' },
      { message: 'x', coAuthors: [{ name: 'A', email: '' }] },
    ],
  },
  'commit.amendMessage': { valid: { message: 'Reword' }, invalid: [{ message: '' }] },
  'branch.create': {
    valid: { name: 'feature/x', startPoint: 'HEAD~1' },
    invalid: [{ name: 'a..b' }, { name: 'refs/tags/x' }, { name: '-x' }],
  },
  'branch.delete': {
    valid: { names: ['a', 'refs/heads/b'] },
    invalid: [
      { names: [] },
      { names: ['bad..name'], remote: false, force: false },
      { names: ['-x'], remote: true },
      { names: ['x y'] },
    ],
  },
  'branch.rename': {
    valid: { from: 'a', to: 'b' },
    invalid: [{ from: 'a' }, { from: 'a', to: 'b..c' }],
  },
  'branch.checkout': {
    valid: { target: 'main', policy: 'autostash' },
    invalid: [{ target: 'main', policy: 'yolo' }, { target: '' }],
  },
  'branch.setUpstream': {
    valid: { branch: 'main', upstream: 'origin/main' },
    invalid: [{ branch: 'main' }, { branch: 'main', upstream: '' }],
  },
  'tag.create': {
    valid: { name: 'v1.0', message: 'Release' },
    invalid: [{ name: 'v1^' }, { name: 'refs/heads/x' }, { name: '-v' }],
  },
  'tag.delete': { valid: { names: ['v1'] }, invalid: [{ names: [] }] },
  'tag.rename': { valid: { from: 'v1', to: 'v2' }, invalid: [{ from: 'v1', to: 'bad name' }] },
  'tag.move': { valid: { name: 'v1', target: 'HEAD' }, invalid: [{ name: 'v1' }] },
  'stash.push': {
    valid: { message: 'wip', paths: ['a.txt'] },
    invalid: [{ staged: true, keepIndex: true }, { message: 'bad\u0001' }],
  },
  'stash.apply': { valid: { index: 0 }, invalid: [{ index: -1 }, { index: 1.5 }] },
  'stash.pop': { valid: { index: 3, reinstateIndex: true }, invalid: [{}] },
  'stash.drop': { valid: { indices: [0, 2] }, invalid: [{ indices: [] }] },
  'stash.applyPaths': { valid: { index: 0, paths: ['a.txt'] }, invalid: [{ index: 0, paths: [] }] },
  'stash.rename': { valid: { index: 0, message: 'better' }, invalid: [{ index: 0, message: ' ' }] },
  reset: {
    valid: { target: 'HEAD~2', mode: 'hard' },
    invalid: [{ target: 'HEAD', mode: 'merge' }],
  },
  revert: {
    valid: { oids: [oid], mainline: 1 },
    invalid: [{ oids: [] }, { oids: [oid], mainline: 0 }],
  },
  'worktree.add': {
    valid: { path: '/tmp/wt', newBranch: 'x' },
    invalid: [{ path: 'relative' }, { path: '/tmp/wt', branch: 'a', detach: true }],
  },
  'worktree.remove': { valid: { path: '/tmp/wt' }, invalid: [{ path: '' }] },
  'worktree.lock': {
    valid: { path: '/tmp/wt', reason: 'usb' },
    invalid: [{ path: '/tmp/wt', reason: 'a\u0000' }],
  },
  'worktree.unlock': { valid: { path: 'C:\\wt' }, invalid: [{}] },
  'worktree.prune': { valid: {}, invalid: [{ extra: true }] },
  'submodule.add': {
    valid: { url: 'https://example.com/r.git', path: 'vendor/r' },
    invalid: [
      { url: '-oops', path: 'x' },
      { url: 'u', path: '../x' },
    ],
  },
  'submodule.init': { valid: {}, invalid: [{ paths: [] }] },
  'submodule.update': { valid: { paths: ['vendor/r'] }, invalid: [{ paths: ['/abs'] }] },
  'submodule.remove': { valid: { path: 'vendor/r' }, invalid: [{}] },
  'ignore.add': {
    valid: { pattern: '*.log' },
    invalid: [
      { pattern: '' },
      { pattern: 'a\nb' },
      { pattern: '# comment' },
      { pattern: 'x', file: 'other' },
    ],
  },
  'ignore.stopTracking': { valid: { paths: ['a.txt'] }, invalid: [{ paths: [] }] },
  'hooks.setHooksPath': { valid: { path: null }, invalid: [{ path: '' }, { path: ' x' }] },
  'hooks.setEnabled': {
    valid: { name: 'pre-commit', enabled: false },
    invalid: [
      { name: '../x', enabled: true },
      { name: 'pre-commit.sample', enabled: true },
    ],
  },
};

describe('localHandlers', () => {
  it('has exactly one handler per local command kind (every Round 1 kind but signing)', () => {
    expect(handlers.map((h) => h.type).sort()).toEqual([...localCommandKinds].sort());
    expect(new Set(handlers.map((h) => h.type)).size).toBe(handlers.length);
    expect([...localCommandKinds, 'signing.configure'].sort()).toEqual([...commandKinds].sort());
  });

  it('registers into a registry without conflicts', () => {
    const registry = new CommandRegistry();
    for (const h of handlers) registry.register(h);
    expect(registry.list()).toHaveLength(localCommandKinds.length);
    expect(registry.list().every((d) => d.kind === 'local')).toBe(true);
  });

  it('every handler has an undo guarantees row; only prune and submodule.update are not undoable', () => {
    for (const h of handlers) expect(undoGuarantees[h.type], h.type).toBeDefined();
    expect(
      handlers
        .filter((h) => !h.undoable)
        .map((h) => h.type)
        .sort(),
    ).toEqual(['submodule.update', 'worktree.prune']);
  });

  it('local writes are queued-only except submodule update (cooperative)', () => {
    for (const h of handlers) {
      expect(h.cancellable, h.type).toBe(
        h.type === 'submodule.update' ? 'cooperative' : 'queued-only',
      );
    }
  });

  it('commands that discard worktree data are the ones whose guarantee is backupOnly or that back up', () => {
    for (const h of handlers) {
      const p = h.schema.parse(samples[h.type]?.valid);
      const discards = h.discardsWorktree(p);
      if (undoGuarantees[h.type].worktree === 'backupOnly' && h.type !== 'stash.drop') {
        expect(discards, h.type).not.toBe(false);
      }
    }
  });
});

describe.each(localCommandKinds)('%s', (kind) => {
  const h = handler(kind);
  const sample = samples[kind];

  it('accepts a valid sample and rejects invalid ones', () => {
    expect(sample, `missing sample for ${kind}`).toBeDefined();
    const parsed = h.schema.safeParse(sample?.valid);
    expect(parsed.success, JSON.stringify(parsed.error?.issues)).toBe(true);
    for (const bad of sample?.invalid ?? [])
      expect(h.schema.safeParse(bad).success, JSON.stringify(bad)).toBe(false);
  });

  it('parsing is idempotent (the journal stores parsed params and parses them again)', () => {
    const once = h.schema.parse(sample?.valid);
    expect(h.schema.parse(once)).toEqual(once);
    expect(JSON.parse(JSON.stringify(once))).toEqual(once);
  });

  it('describes, touches and scopes its snapshot', () => {
    const p = h.schema.parse(sample?.valid);
    const d = h.describe(p);
    expect(d.key).toMatch(/^local\./);
    expect(d.fallback.length).toBeGreaterThan(0);
    const touches = h.touches(p);
    expect(touches.length).toBeGreaterThan(0);
    for (const a of touches) expect(changeAreas).toContain(a);
    const refs = h.refsTouched(p);
    if (refs !== 'head' && refs !== 'all') for (const r of refs) expect(r).toMatch(/^refs\//);
    const discards = h.discardsWorktree(p);
    if (discards !== false) for (const ps of discards) expect(ps.path.length).toBeGreaterThan(0);
  });
});

describe('metadata details', () => {
  const parse = (kind: CommandKind, params: unknown) => handler(kind).schema.parse(params);

  it('stage/unstage touch only the index', () => {
    expect(handler('stage').touches(parse('stage', { paths: 'all' }))).toEqual(['index']);
    expect(handler('stage').discardsWorktree(parse('stage', { paths: 'all' }))).toBe(false);
    expect(handler('stage').refsTouched(parse('stage', { paths: 'all' }))).toEqual([]);
  });

  it('discard backs up its paths (ignored files only on request) and touches the index with `staged`', () => {
    const h = handler('discard');
    const p = parse('discard', { target: { kind: 'paths', paths: ['a', 'b'] } });
    expect(h.discardsWorktree(p)).toEqual([{ path: 'a' }, { path: 'b' }]);
    expect(h.discardsIgnored?.(p)).toBe(false);
    expect(h.touches(p)).toEqual(['worktree']);
    const all = parse('discard', {
      target: { kind: 'paths', paths: 'all' },
      staged: true,
      untracked: true,
      ignored: true,
    });
    expect(h.discardsWorktree(all)).toEqual([{ path: '.' }]);
    expect(h.discardsIgnored?.(all)).toBe(true);
    expect(h.touches(all)).toEqual(['index', 'worktree']);
    const lines = parse('discard', { target: { kind: 'hunks', selection: sel } });
    expect(h.discardsWorktree(lines)).toEqual([{ path: 'src/a.ts' }]);
    expect(h.describe(lines).fallback).toContain('src/a.ts');
    expect(handler('clean').discardsIgnored?.(parse('clean', { ignored: true }))).toBe(true);
  });

  it('commit and reset snapshot the HEAD branch; reset backs up the worktree only for hard/keep', () => {
    expect(handler('commit').refsTouched(parse('commit', { message: 'x' }))).toBe('head');
    expect(
      handler('commit').describe(parse('commit', { message: 'Fix bug\n\nbody' })).fallback,
    ).toBe('Commit: Fix bug');
    expect(handler('commit').describe(parse('commit', { message: 'x', amend: true })).key).toBe(
      'local.commit.describeAmend',
    );
    const reset = handler('reset');
    expect(reset.discardsWorktree(parse('reset', { target: 'HEAD', mode: 'soft' }))).toBe(false);
    expect(reset.discardsWorktree(parse('reset', { target: 'HEAD', mode: 'mixed' }))).toBe(false);
    expect(reset.discardsWorktree(parse('reset', { target: 'HEAD', mode: 'hard' }))).toEqual([
      { path: '.' },
    ]);
    expect(reset.discardsWorktree(parse('reset', { target: 'HEAD', mode: 'keep' }))).toEqual([
      { path: '.' },
    ]);
    expect(reset.touches(parse('reset', { target: 'HEAD', mode: 'soft' }))).toEqual([
      'head',
      'refs',
    ]);
    expect(reset.touches(parse('reset', { target: 'HEAD', mode: 'mixed' }))).toEqual([
      'head',
      'refs',
      'index',
    ]);
  });

  it('branch and tag commands name the refs they touch (short names completed)', () => {
    expect(handler('branch.create').refsTouched(parse('branch.create', { name: 'x' }))).toEqual([
      'refs/heads/x',
    ]);
    expect(
      handler('branch.delete').refsTouched(
        parse('branch.delete', { names: ['x', 'refs/heads/x', 'y'] }),
      ),
    ).toEqual(['refs/heads/x', 'refs/heads/y']);
    expect(
      handler('branch.delete').refsTouched(
        parse('branch.delete', { names: ['origin/x'], remote: true }),
      ),
    ).toEqual(['refs/remotes/origin/x']);
    expect(
      handler('branch.rename').refsTouched(parse('branch.rename', { from: 'a', to: 'b' })),
    ).toEqual(['refs/heads/a', 'refs/heads/b']);
    expect(
      handler('branch.checkout').refsTouched(parse('branch.checkout', { target: 'main' })),
    ).toEqual([]);
    expect(
      handler('branch.checkout').refsTouched(
        parse('branch.checkout', { target: 'main', createBranch: 'n' }),
      ),
    ).toEqual(['refs/heads/n']);
    expect(
      handler('branch.checkout').discardsWorktree(parse('branch.checkout', { target: 'main' })),
    ).toEqual([{ path: '.' }]);
    expect(
      handler('tag.rename').refsTouched(parse('tag.rename', { from: 'v1', to: 'v2' })),
    ).toEqual(['refs/tags/v1', 'refs/tags/v2']);
    expect(
      handler('tag.move').refsTouched(parse('tag.move', { name: 'v1', target: 'HEAD' })),
    ).toEqual(['refs/tags/v1']);
    expect(
      handler('tag.delete').describe(parse('tag.delete', { names: ['a', 'b'] })).fallback,
    ).toBe('Delete 2 tags');
  });

  it('stash commands never snapshot refs/stash (their undo rewrites the list)', () => {
    for (const k of [
      'stash.push',
      'stash.apply',
      'stash.pop',
      'stash.drop',
      'stash.applyPaths',
      'stash.rename',
    ] as const) {
      expect(handler(k).refsTouched(parse(k, samples[k]?.valid)), k).toEqual([]);
    }
    expect(handler('stash.drop').describe(parse('stash.drop', { indices: [1, 2] })).fallback).toBe(
      'Delete 2 stashes',
    );
  });

  it('commit and staging may run during an operation; history rewrites may not', () => {
    expect(handler('commit').allowDuringOperation).toEqual(['merge', 'cherryPick', 'revert']);
    expect(handler('stage').allowDuringOperation).toBe(true);
    expect(handler('discard').allowDuringOperation).toBe(true);
    for (const k of ['reset', 'revert', 'branch.checkout', 'stash.push', 'stash.pop'] as const) {
      expect(handler(k).allowDuringOperation, k).toBeUndefined();
    }
  });
});
