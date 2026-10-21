import { describe, expect, it } from 'vitest';

import {
  unsafeOid,
  unsafeRefName,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Commit,
  type Oid,
} from '@git-averse/domain';

import { errCode, unwrapOk } from '../__fixtures__/helpers.js';
import { utf8 } from '../internal/bytes.js';
import {
  buildHunks,
  diffTexts,
  editScript,
  renderHunks,
  splitLines,
} from '../internal/line-diff.js';

import { CommitIndex } from './commit-index.js';
import { scenarioFromSnapshot, type FixtureSnapshot } from './from-snapshot.js';
import {
  blobId,
  buildTrees,
  commitId,
  compareTreeEntries,
  formatOffset,
  splitMessage,
  treeId,
} from './git-objects.js';
import { InMemoryReadModel } from './in-memory-read-model.js';
import { pathspecMatcher } from './pathspec.js';
import { scenarioBuilder } from './scenario-builder.js';
import { blobKey } from './scenario-data.js';

describe('git object ids', () => {
  it('match well-known git ids', () => {
    expect(blobId('sha1', new Uint8Array())).toBe('e69de29bb2d1d6434b8b29ae775ad8c2e48c5391');
    expect(blobId('sha1', utf8('hello\n'))).toBe('ce013625030ba8dba906f756967f9e9ca394464a');
    expect(blobId('sha256', new Uint8Array())).toBe(
      '473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813',
    );
    expect(treeId('sha1', [])).toBe('4b825dc642cb6eb9a060e54bf8d69288fbee4904');
    expect(treeId('sha256', [])).toBe(
      '6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321',
    );
  });

  it('a tree with one file matches `git mktree`', () => {
    // printf 'hello\n' > hello.txt; git add hello.txt; git write-tree
    const tree = buildTrees('sha1', new Map([['hello.txt', { content: utf8('hello\n') }]]));
    expect(tree.get('')?.oid).toBe('aaa96ced2d9a1c8e72c56b253a0e2fe78393feb7');
  });

  it('orders tree entries as git does (directories compare as name/)', () => {
    const e = (name: string, mode: string) => ({ name, mode, oid: unsafeOid('0'.repeat(40)) });
    const sorted = [
      e('a.txt', '100644'),
      e('a', '40000'),
      e('a-b', '100644'),
      e('B', '100644'),
    ].sort(compareTreeEntries);
    expect(sorted.map((x) => x.name)).toEqual(['B', 'a-b', 'a.txt', 'a']);
  });

  it('builds nested trees and keeps modes', () => {
    const trees = buildTrees(
      'sha1',
      new Map([
        ['a/b/c.txt', { content: utf8('c') }],
        ['a/x.sh', { content: utf8('x'), mode: '100755' }],
        ['top', { content: utf8('t') }],
      ]),
    );
    expect([...trees.keys()].sort()).toEqual(['', 'a', 'a/b']);
    expect(trees.get('a')?.entries.map((x) => `${x.mode} ${x.name}`)).toEqual([
      '40000 b',
      '100755 x.sh',
    ]);
    expect(trees.get('')?.entries.map((x) => x.name)).toEqual(['a', 'top']);
  });

  it('commit ids depend on every field', () => {
    const sig = { name: 'A', email: 'a@x', time: 1, offsetMinutes: 0 };
    const base = {
      tree: treeId('sha1', []),
      parents: [],
      author: sig,
      committer: sig,
      message: 'm\n',
    };
    const id = commitId('sha1', base);
    expect(id).toMatch(/^[0-9a-f]{40}$/);
    expect(commitId('sha1', { ...base, message: 'n\n' })).not.toBe(id);
    expect(commitId('sha1', { ...base, author: { ...sig, offsetMinutes: -330 } })).not.toBe(id);
    expect(commitId('sha256', base)).toHaveLength(64);
  });

  it('formats offsets and splits messages like %s/%b', () => {
    expect(formatOffset(0)).toBe('+0000');
    expect(formatOffset(-330)).toBe('-0530');
    expect(formatOffset(60)).toBe('+0100');
    expect(splitMessage('subject\n')).toEqual({ subject: 'subject', body: '' });
    expect(splitMessage('\n\nfolded\nsubject\n\nbody 1\n\nbody 2\n\n')).toEqual({
      subject: 'folded subject',
      body: 'body 1\n\nbody 2',
    });
    expect(splitMessage('crlf\r\n\r\nbody\r\n')).toEqual({ subject: 'crlf', body: 'body' });
    expect(splitMessage('')).toEqual({ subject: '', body: '' });
  });
});

describe('CommitIndex', () => {
  const c = (oid: string, parents: string[], time: number): Commit => {
    const sig = { name: 'n', email: 'e', time, offsetMinutes: 0 };
    return {
      oid: unsafeOid(oid.repeat(40)),
      tree: unsafeOid('f'.repeat(40)),
      parents: parents.map((x) => unsafeOid(x.repeat(40))),
      author: sig,
      committer: sig,
      subject: oid,
      body: '',
    };
  };
  const o = (x: string): Oid => unsafeOid(x.repeat(40));
  // a <- b <- d (merge of b and c), a <- c ; e is unrelated; parent 9 is missing (shallow).
  const index = new CommitIndex([
    c('d', ['b', 'c'], 4),
    c('c', ['a'], 3),
    c('b', ['a'], 2),
    c('a', ['9'], 1),
    c('e', [], 5),
  ]);

  it('ancestry, ignoring missing parents', () => {
    expect(index.size).toBe(5);
    expect([...index.ancestors([o('d')])].sort()).toEqual([o('a'), o('b'), o('c'), o('d')]);
    expect([...index.ancestors([o('d')], true)].sort()).toEqual([o('a'), o('b'), o('d')]);
    expect(index.parents(o('a'))).toEqual([]);
    expect(index.parents(o('7'))).toEqual([]);
    expect(index.isAncestor(o('a'), o('d'))).toBe(true);
    expect(index.isAncestor(o('d'), o('a'))).toBe(false);
  });

  it('merge base and ahead/behind', () => {
    expect(index.mergeBase(o('b'), o('c'))).toBe(o('a'));
    expect(index.mergeBase(o('d'), o('c'))).toBe(o('c'));
    expect(index.mergeBase(o('d'), o('e'))).toBeNull();
    expect(index.aheadBehind(o('d'), o('c'))).toEqual({ ahead: 2, behind: 0 });
    expect(index.aheadBehind(o('b'), o('c'))).toEqual({ ahead: 1, behind: 1 });
  });

  it('walks with children before parents, excluding hidden history', () => {
    expect(index.walk([o('d')], [], 'date')).toEqual([o('d'), o('c'), o('b'), o('a')]);
    expect(index.walk([o('d')], [o('b')], 'date')).toEqual([o('d'), o('c')]);
    expect(index.walk([o('d'), o('e')], [], 'date')[0]).toBe(o('e'));
    expect(index.walk([o('d')], [], 'topo')).toEqual([o('d'), o('b'), o('c'), o('a')]);
    expect(index.walk([o('7')], [], 'topo')).toEqual([]);
    expect(index.byPrefix('ccc')).toEqual([o('c')]);
    expect(index.oids()).toHaveLength(5);
  });

  it('criss-cross merges have two best merge bases; one is chosen deterministically', () => {
    const cc = new CommitIndex([
      c('1', [], 1),
      c('2', ['1'], 2),
      c('3', ['1'], 3),
      c('4', ['2', '3'], 4),
      c('5', ['3', '2'], 5),
    ]);
    expect(cc.mergeBase(o('4'), o('5'))).toBe(o('3'));
  });
});

describe('pathspecMatcher', () => {
  it('literal, glob, exclude, icase, top-level and "."', () => {
    expect(pathspecMatcher(undefined)('x')).toBe(true);
    expect(pathspecMatcher([])('x')).toBe(true);
    const lit = pathspecMatcher([{ path: 'src/*.ts' }]);
    expect(lit('src/*.ts')).toBe(true);
    expect(lit('src/a.ts')).toBe(false);
    const glob = pathspecMatcher([{ path: 'src/*.ts', magic: 'glob' }]);
    expect(glob('src/a.ts')).toBe(true);
    expect(glob('src/deep/a.ts')).toBe(false);
    const deep = pathspecMatcher([{ path: 'src/**/a?.ts', magic: 'glob' }]);
    expect(deep('src/x/y/ab.ts')).toBe(true);
    expect(deep('src/ab.ts')).toBe(true);
    const dir = pathspecMatcher([{ path: 'docs/' }]);
    expect(dir('docs/a.md')).toBe(true);
    expect(dir('docs2/a.md')).toBe(false);
    const ex = pathspecMatcher([{ path: 'vendor', magic: 'exclude' }]);
    expect(ex('vendor/x')).toBe(false);
    expect(ex('src/x')).toBe(true);
    expect(pathspecMatcher([{ path: '.' }])('anything/at/all')).toBe(true);
    expect(pathspecMatcher([{ path: 'README', magic: 'icase' }])('readme')).toBe(true);
    expect(pathspecMatcher([{ path: 'a b/(x)', magic: 'glob' }])('a b/(x)/f')).toBe(true);
  });
});

describe('line diff', () => {
  it('splits lines and detects a missing final newline', () => {
    expect(splitLines('')).toEqual({ lines: [], noNewline: false });
    expect(splitLines('a\nb\n')).toEqual({ lines: ['a', 'b'], noNewline: false });
    expect(splitLines('a\nb')).toEqual({ lines: ['a', 'b'], noNewline: true });
  });

  it('edit scripts are minimal and put deletions first', () => {
    expect(editScript(['a', 'b', 'c'], ['a', 'x', 'c'])).toEqual([
      'context',
      'del',
      'add',
      'context',
    ]);
    expect(editScript([], ['a'])).toEqual(['add']);
    expect(editScript(['a'], [])).toEqual(['del']);
  });

  it('degrades to delete-all/add-all on huge inputs', () => {
    const a = Array.from({ length: 3000 }, (_, i) => `a${String(i)}`);
    const b = Array.from({ length: 3000 }, (_, i) => `b${String(i)}`);
    const ops = editScript(a, b);
    expect(ops.slice(0, 3000).every((x) => x === 'del')).toBe(true);
    expect(ops.length).toBe(6000);
  });

  it('builds hunks with git line numbers, merges nearby changes, renders text', () => {
    const lines = diffTexts('1\n2\n3\n4\n5\n6\n7\n8\n9\n', '1\n2\nX\n4\n5\n6\n7\nY\n9\n');
    const one = buildHunks(lines, 3);
    expect(one).toHaveLength(1);
    expect(one[0]?.header).toEqual({ oldStart: 1, oldLines: 9, newStart: 1, newLines: 9 });
    const two = buildHunks(lines, 1);
    expect(two.map((h) => h.header)).toEqual([
      { oldStart: 2, oldLines: 3, newStart: 2, newLines: 3 },
      { oldStart: 7, oldLines: 3, newStart: 7, newLines: 3 },
    ]);
    expect(renderHunks(two)).toBe(
      '@@ -2,3 +2,3 @@\n 2\n-3\n+X\n 4\n@@ -7,3 +7,3 @@\n 7\n-8\n+Y\n 9\n',
    );
    expect(buildHunks(diffTexts('same\n', 'same\n'), 3)).toEqual([]);
  });

  it('new and deleted files start at line 0 on the empty side', () => {
    const add = buildHunks(diffTexts('', 'a\n'), 3);
    expect(add[0]?.header).toEqual({ oldStart: 0, oldLines: 0, newStart: 1, newLines: 1 });
    expect(renderHunks(add)).toBe('@@ -0,0 +1 @@\n+a\n');
    const del = buildHunks(diffTexts('a\nb\n', ''), 3);
    expect(del[0]?.header).toEqual({ oldStart: 1, oldLines: 2, newStart: 0, newLines: 0 });
  });

  it('marks a missing final newline and renders the marker', () => {
    const h = buildHunks(diffTexts('a\nb', 'a\nb\n'), 3);
    expect(renderHunks(h)).toBe('@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n');
    const both = buildHunks(diffTexts('x\nsame', 'y\nsame'), 3);
    expect(renderHunks(both)).toBe(
      '@@ -1,2 +1,2 @@\n-x\n+y\n same\n\\ No newline at end of file\n',
    );
  });

  it('renders hunk sections; CRLF lines keep their CR in the text, as git prints them', () => {
    const lines = diffTexts('a\r\nkeep\r\n', 'b\r\nkeep\r\n');
    expect(lines.map((l) => l.text)).toEqual(['a\r', 'b\r', 'keep\r']);
    const h = buildHunks(lines, 0).map((x) => ({
      ...x,
      header: { ...x.header, section: 'function f()' },
    }));
    expect(renderHunks(h)).toBe('@@ -1 +1 @@ function f()\n-a\r\n+b\r\n');
  });

  it('a CRLF line and the same line with LF differ', () => {
    expect(diffTexts('a\r\n', 'a\n').map((l) => l.kind)).toEqual(['del', 'add']);
  });
});

describe('scenarioBuilder', () => {
  it('is deterministic and computes consistent ids', () => {
    const make = () =>
      scenarioBuilder()
        .commit('a', { files: { 'x.txt': 'x\n' } })
        .commit('b', { files: { 'x.txt': null, 'y/z.txt': 'z\n' } });
    const one = make();
    const two = make();
    expect(one.oid('b')).toBe(two.oid('b'));
    const data = one.build();
    const b = data.commits.find((c) => c.oid === one.oid('b'));
    expect(b?.parents).toEqual([one.oid('a')]);
    expect(data.blobs[blobKey(one.oid('b'), 'y/z.txt')]).toEqual(utf8('z\n'));
    expect(data.blobs[blobKey(one.oid('b'), 'x.txt')]).toBeUndefined();
    const tree = buildTrees('sha1', new Map([['y/z.txt', { content: utf8('z\n') }]])).get('')?.oid;
    expect(b?.tree).toBe(tree);
  });

  it('an empty builder is an unborn main branch', () => {
    const data = scenarioBuilder().build();
    expect(data.status.head).toEqual({ kind: 'unborn', ref: 'refs/heads/main' });
    expect(data.refs).toEqual([]);
    expect(data.worktrees).toEqual([
      { path: '/repo', branch: 'refs/heads/main', isBare: false, isDetached: false, isMain: true },
    ]);
    expect(data.repo).toMatchObject({ gitDir: '/repo/.git', isBare: false, objectFormat: 'sha1' });
  });

  it('honours options: id, path, initial branch, identity and start time', () => {
    const b = scenarioBuilder({
      id: 'my-id',
      path: '/work/My Repo',
      initialBranch: 'trunk',
      identity: { name: 'Ann', email: 'ann@x' },
      startTime: 100,
    }).commit('a');
    const data = b.build();
    expect(data.repo.id).toBe('my-id');
    expect(data.repo.gitDir).toBe('/work/My Repo/.git');
    expect(data.refs[0]?.name).toBe('refs/heads/trunk');
    expect(data.commits[0]?.author).toEqual({
      name: 'Ann',
      email: 'ann@x',
      time: 100,
      offsetMinutes: 0,
    });
  });

  it('rejects duplicate labels and unknown revisions', () => {
    const b = scenarioBuilder().commit('a');
    expect(() => b.commit('a')).toThrow(/duplicate label/);
    expect(() => b.branch('x', { at: 'nope' })).toThrow(/unknown revision/);
    expect(() => b.oid('nope')).toThrow(/unknown label/);
    expect(() => scenarioBuilder().branch('x')).toThrow(/needs a commit/);
    expect(() => scenarioBuilder().tag('x')).toThrow(/needs a commit/);
    expect(() => scenarioBuilder().merge('m', 'x')).toThrow(/needs a commit/);
    expect(() => scenarioBuilder().stash({ files: {} })).toThrow(/needs a commit/);
    expect(() => scenarioBuilder().remoteBranch('o', 'x')).toThrow(/needs a commit/);
  });

  it('detached HEAD, octopus merges, explicit parents and linked worktrees', () => {
    const b = scenarioBuilder()
      .commit('a')
      .branch('x')
      .branch('y')
      .commit('b')
      .merge('oct', ['x', 'y'], { message: 'Octopus' })
      .commit('orphan', { parents: [] })
      .checkout('a')
      .linkedWorktree('/wt/one', { branch: 'x' })
      .linkedWorktree('/wt/two', { detachAt: 'b', locked: 'usb drive' })
      .linkedWorktree('/wt/three', { locked: '' });
    const data = b.build();
    expect(data.status.head).toEqual({ kind: 'detached', oid: b.oid('a') });
    expect(data.commits.find((c) => c.subject === 'Octopus')?.parents).toHaveLength(3);
    expect(data.commits.find((c) => c.subject === 'orphan')?.parents).toEqual([]);
    expect(data.worktrees.map((w) => [w.path, w.branch, w.isDetached, w.locked])).toEqual([
      ['/repo', undefined, true, undefined],
      ['/wt/one', 'refs/heads/x', false, undefined],
      ['/wt/two', undefined, true, { reason: 'usb drive' }],
      ['/wt/three', undefined, true, {}],
    ]);
    expect(data.refs.find((r) => r.name === 'refs/heads/x')?.worktreePath).toBe('/wt/one');
  });

  it('upstream tracking: ahead/behind and gone', () => {
    const data = scenarioBuilder()
      .commit('a')
      .remoteBranch('origin', 'main')
      .commit('b')
      .upstream('main', 'origin')
      .branch('lost')
      .upstream('lost', 'origin', 'deleted')
      .build();
    const main = data.refs.find((r) => r.name === 'refs/heads/main');
    expect(main?.track).toEqual({ ahead: 1, behind: 0 });
    expect(main?.upstreamRemote).toBe('origin');
    expect(data.status.upstream).toEqual({ ref: 'refs/remotes/origin/main', ahead: 1, behind: 0 });
    expect(data.refs.find((r) => r.name === 'refs/heads/lost')?.track).toEqual({
      ahead: 0,
      behind: 0,
      gone: true,
    });
  });

  it('stashes resolve and diff through the read model', async () => {
    const b = scenarioBuilder()
      .commit('a', { files: { 'f.txt': '1\n' } })
      .stash({ files: { 'f.txt': '2\n' } });
    const data = b.build();
    const m = new InMemoryReadModel(data);
    const s = data.stashes[0];
    expect(s?.message).toMatch(/^WIP on main: [0-9a-f]{7} a$/);
    expect(unwrapOk(await m.log.revParse(data.repo, unsafeRevspec('stash@{0}^1')))).toBe(
      b.oid('a'),
    );
    expect(unwrapOk(await m.log.revParse(data.repo, unsafeRevspec('stash@{0}^2')))).toBe(
      s?.indexOid,
    );
    expect(unwrapOk(await m.log.revParse(data.repo, unsafeRevspec('stash@{0}^2^')))).toBe(
      b.oid('a'),
    );
    expect(errCode(await m.log.revParse(data.repo, unsafeRevspec('stash@{0}^4')))).toBe(
      'UnknownRevision',
    );
    const blob = unwrapOk(
      await m.blob.read(data.repo, unsafeRevspec('stash@{0}'), unsafeRepoRelativePath('f.txt'), {}),
    );
    expect(new TextDecoder().decode(blob.bytes)).toBe('2\n');
  });

  it('derives status entries from index and worktree overlays', () => {
    const data = scenarioBuilder()
      .commit('a', { files: { 'keep.txt': 'k\n', 'gone.txt': 'g\n', 'mod.txt': 'm\n' } })
      .index({ 'gone.txt': null, 'added.txt': 'a\n' })
      .index({ 'mod.txt': 'm2\n' })
      .worktree({ 'added.txt': null, 'new.txt': 'n\n' })
      .build();
    expect(
      data.status.entries.map((e) => `${e.index}${e.worktree} ${e.path} ${e.modes.worktree}`),
    ).toEqual([
      'AD added.txt 000000',
      'D. gone.txt 000000',
      'M. mod.txt 100644',
      '?? new.txt 000000',
    ]);
    expect(data.index?.['mod.txt']).toEqual(utf8('m2\n'));
  });
});

describe('scenarioFromSnapshot', () => {
  const oid = (c: string): string => c.repeat(40);
  const snapshot: FixtureSnapshot = {
    objectFormat: 'sha1',
    bare: false,
    shallow: true,
    state: {
      head: { kind: 'branch', ref: 'refs/heads/main', oid: oid('b') },
      refs: {
        'refs/heads/main': oid('b'),
        'refs/heads/feature': oid('a'),
        'refs/tags/v1': oid('c'),
        'refs/tags/light': oid('a'),
        'refs/stash': oid('d'),
      },
    },
    commits: [
      {
        oid: oid('b'),
        parents: [oid('a')],
        tree: oid('e'),
        author: { name: 'A', email: 'a@x', time: 20 },
        committer: { name: 'C', email: 'c@x', time: 21 },
        message: 'Second\n\nBody text\n',
      },
      {
        oid: oid('a'),
        parents: [],
        tree: oid('e'),
        author: { name: 'A', email: 'a@x', time: 10 },
        committer: { name: 'A', email: 'a@x', time: 10 },
        message: 'First\n',
      },
    ],
    tags: [
      { name: 'v1', oid: oid('c'), target: oid('a'), annotated: true },
      { name: 'light', oid: oid('a'), target: oid('a'), annotated: false },
    ],
    stashes: [{ ref: 'stash@{0}', oid: oid('d'), message: 'On main: wip' }],
    worktrees: [
      {
        path: '/tmp/repo',
        head: oid('b'),
        branch: 'refs/heads/main',
        detached: false,
        bare: false,
        locked: false,
      },
      { path: '/tmp/wt', head: oid('a'), detached: true, bare: false, locked: true },
    ],
  };
  const location = { path: '/tmp/repo', gitDir: '/tmp/repo/.git', commonDir: '/tmp/repo/.git' };

  it('converts commits, refs (annotated tags peeled), head and worktrees', () => {
    const data = scenarioFromSnapshot(snapshot, location);
    expect(data.repo).toMatchObject({
      id: 'fixture:/tmp/repo/.git',
      worktree: '/tmp/repo',
      isShallow: true,
      objectFormat: 'sha1',
    });
    expect(data.commits[0]).toMatchObject({ subject: 'Second', body: 'Body text' });
    expect(data.commits[0]?.committer).toEqual({
      name: 'C',
      email: 'c@x',
      time: 21,
      offsetMinutes: 0,
    });
    expect(data.refs.map((r) => r.name)).toEqual([
      'refs/heads/feature',
      'refs/heads/main',
      'refs/stash',
      'refs/tags/light',
      'refs/tags/v1',
    ]);
    expect(data.refs.find((r) => r.name === 'refs/tags/v1')).toMatchObject({
      objectType: 'tag',
      peeled: oid('a'),
    });
    expect(data.refs.find((r) => r.name === 'refs/heads/main')?.isHead).toBe(true);
    expect(data.status.head).toEqual({ kind: 'branch', ref: 'refs/heads/main', oid: oid('b') });
    expect(data.status.stashCount).toBe(1);
    expect(data.worktrees).toEqual([
      {
        path: '/tmp/repo',
        head: oid('b'),
        branch: 'refs/heads/main',
        isBare: false,
        isDetached: false,
        isMain: true,
      },
      {
        path: '/tmp/wt',
        head: oid('a'),
        isBare: false,
        isDetached: true,
        locked: {},
        isMain: false,
      },
    ]);
    // Stash commit not in the snapshot: base and index fall back to the null oid.
    expect(data.stashes[0]).toMatchObject({
      index: 0,
      baseOid: '0'.repeat(40),
      message: 'On main: wip',
    });
  });

  it('accepts supplied blobs, config, status, stashes and ref overrides', async () => {
    const data = scenarioFromSnapshot(snapshot, location, {
      id: 'custom',
      blobs: { [blobKey(oid('b'), 'a.txt')]: utf8('A\n') },
      config: [{ key: 'user.name', value: 'x', scope: 'local', origin: 'file:.git/config' }],
      status: { truncated: true },
      stashes: [],
      refOverrides: { 'refs/heads/main': { upstream: unsafeRefName('refs/remotes/origin/main') } },
    });
    expect(data.repo.id).toBe('custom');
    expect(data.status.truncated).toBe(true);
    expect(data.status.stashCount).toBeUndefined();
    expect(data.refs.find((r) => r.name === 'refs/heads/main')?.upstream).toBe(
      'refs/remotes/origin/main',
    );
    const m = new InMemoryReadModel(data);
    expect(unwrapOk(await m.config.get(data.repo, 'user.name'))).toBe('x');
    expect(
      new TextDecoder().decode(
        unwrapOk(
          await m.blob.read(data.repo, unsafeRevspec('HEAD'), unsafeRepoRelativePath('a.txt'), {}),
        ).bytes,
      ),
    ).toBe('A\n');
  });

  it('bare and unborn snapshots', () => {
    const bare = scenarioFromSnapshot(
      {
        ...snapshot,
        bare: true,
        state: { head: { kind: 'unborn', ref: 'refs/heads/main' }, refs: {} },
        commits: [],
        tags: [],
        stashes: [],
        worktrees: [],
      },
      { path: 'C:\\srv\\r.git', gitDir: 'C:\\srv\\r.git', commonDir: 'C:\\srv\\r.git' },
    );
    expect(bare.repo.worktree).toBeNull();
    expect(bare.status.head).toEqual({ kind: 'unborn', ref: 'refs/heads/main' });
    const odd = scenarioFromSnapshot(
      { ...snapshot, state: { ...snapshot.state, head: { kind: 'weird' } } },
      { path: '/a b', gitDir: '/a b/.git', commonDir: '/a b/.git' },
    );
    expect(odd.status.head.kind).toBe('unborn');
    expect(odd.repo.id).toBe('fixture:/a_b/.git');
  });
});
