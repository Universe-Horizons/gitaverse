/**
 * Wire schemas: every command kind accepts its valid parameters (and the handler's own schema
 * agrees), rejects invalid ones with field paths, and refuses unknown keys.
 */
import { describe, expect, it } from 'vitest';

import {
  commandKinds,
  localHandlers,
  signingHandlers,
  type CommandKind,
} from '@git-averse/application';
import { InMemoryFileSystem } from '@git-averse/testing';

import { commandKindMethods } from './method-names.js';
import {
  commandSchemas,
  commandSpecParam,
  localSchemas,
  nativeShapes,
  relativeShapes,
} from './schemas.js';

const oid = 'c'.repeat(40);
const selection = { path: 'src/a.ts', hunks: [{ index: 0, lines: [1, 2] }, { index: 2 }] };

/** A valid parameter object per kind. */
const valid: Record<CommandKind, unknown> = {
  stage: { paths: ['a.txt', 'dir with space/ñ.txt'] },
  unstage: { paths: 'all' },
  stageHunks: { selection, context: 3 },
  unstageHunks: { selection },
  applyPatch: { patch: 'diff --git a/a b/a\n', index: true, worktree: false, reverse: false },
  discard: { target: { kind: 'paths', paths: ['a.txt'] }, untracked: true },
  clean: { paths: ['tmp'], directories: true, ignored: false },
  revertHunkFromCommit: { oid, selection, toIndex: true },
  restoreFromCommit: { oid, paths: ['a.txt'], staged: true },
  commit: { message: 'Subject\n\nBody', coAuthors: [{ name: 'Ada', email: 'ada@example.com' }] },
  'commit.amendMessage': { message: 'reword' },
  'branch.create': { name: 'feature/x', startPoint: 'main', force: false, track: true },
  'branch.delete': { names: ['a', 'b'], force: true, remote: false },
  'branch.rename': { from: 'a', to: 'b' },
  'branch.checkout': { target: 'main', policy: 'autostash', createBranch: 'n', detach: false },
  'branch.setUpstream': { branch: 'main', upstream: 'origin/main' },
  'tag.create': { name: 'v1', target: oid, message: 'Release', sign: false, force: false },
  'tag.delete': { names: ['v1'] },
  'tag.rename': { from: 'v1', to: 'v2' },
  'tag.move': { name: 'v1', target: 'HEAD~1' },
  'stash.push': { message: 'wip', paths: ['a.txt'], includeUntracked: true },
  'stash.apply': { index: 0, reinstateIndex: true },
  'stash.pop': { index: 3 },
  'stash.drop': { indices: [0, 1, 5] },
  'stash.applyPaths': { index: 0, paths: ['a.txt'], staged: false },
  'stash.rename': { index: 1, message: 'new name' },
  reset: { target: 'HEAD~2', mode: 'hard' },
  revert: { oids: [oid], noCommit: true, mainline: 1 },
  'worktree.add': { path: '/tmp/wt', newBranch: 'n', commitish: 'main', detach: false },
  'worktree.remove': { path: '/tmp/wt', force: true, deleteBranch: true },
  'worktree.lock': { path: '/tmp/wt', reason: 'on a usb stick' },
  'worktree.unlock': { path: '/tmp/wt' },
  'worktree.prune': {},
  'submodule.add': { url: 'https://example.com/lib.git', path: 'vendor/lib', branch: 'main' },
  'submodule.init': { paths: ['vendor/lib'] },
  'submodule.update': { paths: ['vendor/lib'], init: true, recursive: true },
  'submodule.remove': { path: 'vendor/lib' },
  'ignore.add': { pattern: '*.log', file: 'root' },
  'ignore.stopTracking': { paths: ['a.txt'] },
  'hooks.setHooksPath': { path: '.githooks' },
  'hooks.setEnabled': { name: 'pre-commit', enabled: false },
  'signing.configure': {
    format: 'ssh',
    key: '~/.ssh/id_ed25519.pub',
    signCommits: true,
    signTags: false,
    scope: 'local',
  },
};

/** An invalid parameter object per kind and the field it must be reported at. */
const invalid: Record<CommandKind, readonly [unknown, string]> = {
  stage: [{ paths: [] }, 'paths'],
  unstage: [{ paths: ['../escape'] }, 'paths'],
  stageHunks: [{ selection: { path: 'a', hunks: [] } }, 'selection.hunks'],
  unstageHunks: [{ selection: { path: 'a', hunks: [{ index: -1 }] } }, 'selection.hunks[0].index'],
  applyPatch: [{ patch: '' }, 'patch'],
  discard: [{ target: { kind: 'paths', paths: [] } }, 'target.paths'],
  clean: [{ paths: [] }, 'paths'],
  revertHunkFromCommit: [{ oid: 'xyz', selection }, 'oid'],
  restoreFromCommit: [{ oid, paths: [] }, 'paths'],
  commit: [{ message: '' }, 'message'],
  'commit.amendMessage': [{ message: 5 }, 'message'],
  'branch.create': [{ name: '' }, 'name'],
  'branch.delete': [{ names: [] }, 'names'],
  'branch.rename': [{ from: 'a' }, 'to'],
  'branch.checkout': [{ target: 'm', policy: 'yolo' }, 'policy'],
  'branch.setUpstream': [{ branch: 'm' }, 'upstream'],
  'tag.create': [{ name: 'v1', message: '' }, 'message'],
  'tag.delete': [{ names: [''] }, 'names[0]'],
  'tag.rename': [{ from: 'a', to: 3 }, 'to'],
  'tag.move': [{ name: 'a' }, 'target'],
  'stash.push': [{ paths: [] }, 'paths'],
  'stash.apply': [{ index: -1 }, 'index'],
  'stash.pop': [{ index: 1.5 }, 'index'],
  'stash.drop': [{ indices: [] }, 'indices'],
  'stash.applyPaths': [{ index: 0, paths: [] }, 'paths'],
  'stash.rename': [{ index: 0, message: '' }, 'message'],
  reset: [{ target: 'HEAD', mode: 'obliterate' }, 'mode'],
  revert: [{ oids: ['nope'] }, 'oids[0]'],
  'worktree.add': [{ path: '' }, 'path'],
  'worktree.remove': [{ path: 'a\0b' }, 'path'],
  'worktree.lock': [{ path: '/p', reason: 'x\0y' }, 'reason'],
  'worktree.unlock': [{}, 'path'],
  'worktree.prune': [{ extra: 1 }, '(root)'],
  'submodule.add': [{ url: '', path: 'a' }, 'url'],
  'submodule.init': [{ paths: [''] }, 'paths[0]'],
  'submodule.update': [{ init: 'yes' }, 'init'],
  'submodule.remove': [{ path: '/abs' }, 'path'],
  'ignore.add': [{ pattern: '', file: 'root' }, 'pattern'],
  'ignore.stopTracking': [{ paths: [] }, 'paths'],
  'hooks.setHooksPath': [{ path: '' }, 'path'],
  'hooks.setEnabled': [{ name: '', enabled: true }, 'name'],
  'signing.configure': [
    { format: 'x509', key: 'k', signCommits: true, signTags: true, scope: 'local' },
    'format',
  ],
};

function fieldsOf(error: { issues: readonly { path: (string | number)[] }[] }): string[] {
  return error.issues.map((i) =>
    i.path.reduce<string>(
      (acc, p) => (typeof p === 'number' ? `${acc}[${String(p)}]` : acc === '' ? p : `${acc}.${p}`),
      '',
    ),
  );
}

describe('command schemas', () => {
  it('has a schema for every command kind and nothing else', () => {
    expect(Object.keys(commandSchemas).sort()).toEqual([...commandKinds].sort());
    expect(Object.keys(valid).sort()).toEqual([...commandKinds].sort());
    expect(Object.keys(invalid).sort()).toEqual([...commandKinds].sort());
  });

  it.each(commandKinds.map((k) => [k] as const))('%s accepts valid parameters', (kind) => {
    const r = commandSchemas[kind].safeParse(valid[kind]);
    expect(r.success, JSON.stringify(r)).toBe(true);
  });

  it.each(commandKinds.map((k) => [k] as const))(
    '%s rejects invalid parameters with the field path',
    (kind) => {
      const [params, field] = invalid[kind];
      const r = commandSchemas[kind].safeParse(params);
      expect(r.success).toBe(false);
      if (!r.success) {
        const fields = fieldsOf(r.error);
        expect(fields.some((f) => f === field || f === '' || f.startsWith(field))).toBe(true);
      }
    },
  );

  it.each(commandKinds.map((k) => [k] as const))('%s refuses unknown keys', (kind) => {
    const r = commandSchemas[kind].safeParse({
      ...(valid[kind] as Record<string, unknown>),
      surprise: true,
    });
    expect(r.success).toBe(false);
  });

  it.each(commandKinds.map((k) => [k] as const))('%s refuses non-objects', (kind) => {
    for (const bad of [null, undefined, 'x', 3, [], true]) {
      expect(commandSchemas[kind].safeParse(bad).success).toBe(false);
    }
  });

  it("what the wire accepts, the command handler's own schema accepts too", () => {
    const handlers = [...localHandlers({ fs: new InMemoryFileSystem() }), ...signingHandlers];
    expect(handlers.map((h) => h.type).sort()).toEqual([...commandKinds].sort());
    for (const h of handlers) {
      const wire: unknown = commandSchemas[h.type].parse(valid[h.type]);
      const own = h.schema.safeParse(wire);
      expect(own.success, `${h.type}: ${JSON.stringify(own)}`).toBe(true);
    }
  });

  it('every handler has a dedicated method and a schema (T)', () => {
    const handlers = [...localHandlers({ fs: new InMemoryFileSystem() }), ...signingHandlers];
    for (const h of handlers) {
      const method = commandKindMethods[h.type];
      expect(Object.keys(localSchemas.methods)).toContain(method);
      expect(localSchemas.commands[h.type]).toBeDefined();
    }
  });

  it('the convenience shapes cover the same fields as the pipeline shapes', () => {
    for (const kind of commandKinds) {
      expect(Object.keys(nativeShapes[kind]).sort()).toEqual(
        Object.keys(relativeShapes[kind]).sort(),
      );
    }
  });

  it('limits: 10k names pass, 10001 fail; huge messages beyond 1 MB fail', () => {
    const names = (n: number) => Array.from({ length: n }, (_, i) => `b${String(i)}`);
    expect(commandSchemas['branch.delete'].safeParse({ names: names(10_000) }).success).toBe(true);
    expect(commandSchemas['branch.delete'].safeParse({ names: names(10_001) }).success).toBe(false);
    expect(commandSchemas.commit.safeParse({ message: 'x'.repeat(1_000_000) }).success).toBe(true);
    expect(commandSchemas.commit.safeParse({ message: 'x'.repeat(1_000_001) }).success).toBe(false);
  });

  it('paths with unicode, spaces and a trailing slash are accepted; NUL, absolute and ".." are not', () => {
    const ok = (p: string) => commandSchemas.stage.safeParse({ paths: [p] }).success;
    expect(ok('dir with space/ñ ü.txt')).toBe(true);
    expect(ok('日本語/ファイル.md')).toBe(true);
    expect(ok('emoji-😀.txt')).toBe(true);
    expect(ok('dir/')).toBe(true);
    expect(ok('a\0b')).toBe(false);
    expect(ok('/etc/passwd')).toBe(false);
    expect(ok('a/../../b')).toBe(false);
    expect(ok('')).toBe(false);
  });

  it('host paths (worktree.*, init.create) must be absolute, POSIX or Windows style', () => {
    const wt = (path: string) => commandSchemas['worktree.add'].safeParse({ path }).success;
    const init = (path: string) =>
      localSchemas.methods['init.create'].params.safeParse({ path }).success;
    for (const good of ['/tmp/wt', 'C:\\repos\\wt', 'D:/repos/wt', '\\\\server\\share\\wt']) {
      expect(wt(good), good).toBe(true);
      expect(init(good), good).toBe(true);
    }
    for (const bad of ['wt', './wt', '../wt', 'repos\\wt', '/tmp/w\0t', '']) {
      expect(wt(bad), JSON.stringify(bad)).toBe(false);
      expect(init(bad), JSON.stringify(bad)).toBe(false);
    }
  });

  it('the native shapes accept absolute and Windows paths (the services convert them)', () => {
    const shape = nativeShapes.stage.paths;
    expect(shape.safeParse(['C:\\repo\\a.txt', '/repo/a.txt', 'a\\b.txt']).success).toBe(true);
    expect(shape.safeParse(['a\0']).success).toBe(false);
  });
});

describe('commands.run spec', () => {
  it('reports nested errors under spec.params through the method schema', () => {
    const m = localSchemas.methods['commands.run'].params;
    const r = m.safeParse({
      repoId: 'cli:/x',
      spec: { type: 'branch.rename', params: { from: 'a', to: 5 } },
    });
    expect(r.success).toBe(false);
    if (!r.success) expect(fieldsOf(r.error)).toContain('spec.params.to');
  });

  it('rejects an unknown kind and extra spec keys', () => {
    expect(commandSpecParam.safeParse({ type: 'rm-rf', params: {} }).success).toBe(false);
    expect(
      commandSpecParam.safeParse({ type: 'worktree.prune', params: {}, extra: 1 }).success,
    ).toBe(false);
    expect(commandSpecParam.safeParse({ type: 'worktree.prune' }).success).toBe(false);
    expect(commandSpecParam.safeParse({ type: 'worktree.prune', params: {} }).success).toBe(true);
  });

  it('accepts every valid sample through the spec', () => {
    for (const kind of commandKinds) {
      expect(commandSpecParam.safeParse({ type: kind, params: valid[kind] }).success, kind).toBe(
        true,
      );
    }
  });
});

describe('method and event schemas', () => {
  it('every method has parameter and result schemas; repository methods need a repoId', () => {
    for (const [name, spec] of Object.entries(localSchemas.methods)) {
      expect(typeof spec.params.safeParse, name).toBe('function');
      expect(typeof spec.result.safeParse, name).toBe('function');
    }
    for (const name of ['undo.entries', 'stash.list', 'hooks.list', 'signing.status'] as const) {
      expect(localSchemas.methods[name].params.safeParse({}).success, name).toBe(false);
    }
    for (const name of ['commands.list', 'init.templates', 'signing.listGpgKeys'] as const) {
      expect(localSchemas.methods[name].params.safeParse({}).success, name).toBe(true);
      expect(localSchemas.methods[name].params.safeParse({ extra: 1 }).success, name).toBe(false);
    }
  });

  it('events: op.finished takes an error DTO, op.output only stdout/stderr', () => {
    const e = localSchemas.events;
    expect(e['op.output'].safeParse({ opId: 'x', stream: 'stdin', text: '' }).success).toBe(false);
    expect(
      e['op.finished'].safeParse({
        opId: 'x',
        result: 'error',
        error: {
          code: 'HookRejected',
          message: { key: 'k', fallback: 'f' },
          retryable: false,
          details: { hookOutput: 'out' },
        },
        warnings: [],
      }).success,
    ).toBe(true);
    expect(e['op.finished'].safeParse({ opId: 'x', result: 'weird', warnings: [] }).success).toBe(
      false,
    );
    expect(e['journal.changed'].safeParse({ repoId: 'r' }).success).toBe(true);
  });
});
