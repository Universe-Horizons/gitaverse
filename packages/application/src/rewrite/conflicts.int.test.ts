/**
 * Conflicts on real repositories: branch-named sides, the parsed conflict model (merge and diff3
 * markers, CRLF, unicode), resolving through the model, free text, a side or a deletion, the
 * leftover-marker warning, path-escape refusal, and the in-progress banner with its watch.
 */
import { mkdir, readFile, rm, symlink } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { Resolve } from '@git-averse/domain';
import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';

import { expectErr, expectOk } from './__fixtures__/checks.js';
import { openRewriteStack, type RewriteStack } from './__fixtures__/rewrite-stack.js';

import type { OperationBanner } from './index.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: RewriteStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

async function open(build: (b: RepoFixtureBuilder) => RepoFixtureBuilder): Promise<RewriteStack> {
  const s = await openRewriteStack(build(RepoFixture.in(env)));
  stacks.push(s);
  return s;
}

const text = 'line 1\nline 2\nline 3\nline 4\nline 5\n';

/** feature and main both change line 3 of `file.txt` (and add `ñandú ✓.txt` differently). */
const clash = (b: RepoFixtureBuilder) =>
  b
    .commit('base', { files: { 'file.txt': text, 'gone.txt': 'keep\n' } })
    .branch('feature', { checkout: true })
    .commit('f', {
      files: {
        'file.txt': text.replace('line 3', 'feature 3'),
        'ñandú ✓.txt': 'feature\n',
        'gone.txt': 'changed on feature\n',
      },
    })
    .checkout('main')
    .exec(['rm', '-q', 'gone.txt'])
    .commit('m', {
      files: { 'file.txt': text.replace('line 3', 'main 3'), 'ñandú ✓.txt': 'main\n' },
    });

const read = (s: RewriteStack, rel: string) => readFile(join(s.repo.path, rel), 'utf8');

async function mergeFeature(s: RewriteStack): Promise<void> {
  const r = expectOk(await s.rw.merge.merge(s.session, 'feature'));
  expect(r.value.status).toBe('stopped');
}

describe('conflict list and model', () => {
  it('lists the conflicted paths with branch-named sides', async () => {
    const s = await open(clash);
    await mergeFeature(s);
    const list = expectOk(await s.rw.conflicts.list(s.session));
    expect(list.operation.kind).toBe('merge');
    expect(list.sides).toEqual({ ours: 'main', theirs: 'feature' });
    expect(list.entries.map((e) => [e.path, e.kind]).sort()).toEqual(
      [
        ['file.txt', 'bothModified'],
        ['gone.txt', 'deletedByUs'],
        ['ñandú ✓.txt', 'bothAdded'],
      ].sort(),
    );
    const stages = expectOk(await s.rw.conflicts.stages(s.session, 'file.txt'));
    expect(new TextDecoder().decode(stages.theirs?.bytes)).toContain('feature 3');
    expectErr(await s.rw.conflicts.stages(s.session, 'README.md'), 'NotFound');
  });

  it('parses the file, resolves it through the model and continues the merge', async () => {
    const s = await open(clash);
    await mergeFeature(s);
    const view = expectOk(await s.rw.conflicts.parse(s.session, join(s.repo.path, 'file.txt')));
    expect(view.path).toBe('file.txt');
    expect(view.file.chunks).toHaveLength(1);
    expect(view.file.chunks[0]?.ours).toBe('main 3\n');
    expect(view.file.chunks[0]?.theirs).toBe('feature 3\n');
    expect(view.labels.ours.display).toBe('main');
    expect(view.labels.theirs.display).toBe('feature');
    const unresolved = await s.rw.conflicts.resolve(s.session, 'file.txt', {
      kind: 'file',
      file: view.file,
    });
    expectErr(unresolved, 'Conflict');
    const both = expectOk(Resolve.takeBoth(view.file, 'theirs-first'));
    const r = expectOk(
      await s.rw.conflicts.resolve(s.session, 'file.txt', { kind: 'file', file: both }),
    );
    expect(r.value.remaining).toBe(2);
    expect(await read(s, 'file.txt')).toBe('line 1\nline 2\nfeature 3\nmain 3\nline 4\nline 5\n');
    expectOk(await s.rw.conflicts.takeSide(s.session, ['ñandú ✓.txt'], 'theirs'));
    expect(await read(s, 'ñandú ✓.txt')).toBe('feature\n');
    expectOk(await s.rw.conflicts.resolve(s.session, 'gone.txt', { kind: 'delete' }));
    const banner = expectOk(await s.rw.operationState.get(s.session));
    expect(banner.conflicts).toHaveLength(0);
    expect(banner.actions.continue).toBe(true);
    expect(expectOk(await s.rw.merge.continue(s.session)).value.status).toBe('completed');
    expect(await s.git(['ls-files', 'gone.txt'])).toBe('');
  });

  it('reads diff3 markers and keeps CRLF line endings of a text resolution', async () => {
    const s = await open((b) => clash(b).config('merge.conflictStyle', 'diff3'));
    await mergeFeature(s);
    const view = expectOk(await s.rw.conflicts.parse(s.session, 'file.txt'));
    expect(view.file.style).toBe('diff3');
    expect(view.file.chunks[0]?.base).toBe('line 3\n');
    expect(view.labels.base).toBeDefined();
    const crlf = 'a\r\nb ✓\r\n';
    expectOk(await s.rw.conflicts.resolve(s.session, 'file.txt', { kind: 'text', text: crlf }));
    expect(await read(s, 'file.txt')).toBe(crlf);
  });

  it('takes ours for every path at once', async () => {
    const s = await open(clash);
    await mergeFeature(s);
    expectOk(await s.rw.conflicts.takeSide(s.session, ['file.txt', 'ñandú ✓.txt'], 'ours'));
    expect(await read(s, 'file.txt')).toBe(text.replace('line 3', 'main 3'));
    const list = expectOk(await s.rw.conflicts.list(s.session));
    expect(list.entries.map((e) => e.path)).toEqual(['gone.txt']);
  });

  it('warns when a path marked resolved still holds conflict markers', async () => {
    const s = await open(clash);
    await mergeFeature(s);
    const r = expectOk(await s.rw.conflicts.markResolved(s.session, ['file.txt']));
    expect(r.warnings.map((w) => w.code)).toEqual(['conflict.markersRemain']);
    expectErr(await s.rw.conflicts.markResolved(s.session, ['file.txt']), 'NotFound');
  });

  it('refuses paths that are not conflicted or lead outside', async () => {
    const s = await open(clash);
    await mergeFeature(s);
    expectErr(
      await s.rw.conflicts.resolve(s.session, 'README.md', { kind: 'text', text: 'x' }),
      'NotFound',
    );
    expectErr(await s.rw.conflicts.parse(s.session, 'README.md'), 'NotFound');
    expectErr(await s.rw.conflicts.parse(s.session, '/elsewhere/file.txt'), 'InvalidArgument');
    expectErr(await s.rw.conflicts.takeSide(s.session, ['../x'], 'ours'), 'InvalidArgument');
    // A modify/delete conflict leaves the surviving side in the worktree, without markers.
    const gone = expectOk(await s.rw.conflicts.parse(s.session, 'gone.txt'));
    expect(gone.file.chunks).toHaveLength(0);
  });

  it('refuses to parse binary and non-UTF-8 conflicts (take a side instead)', async () => {
    const bytes = (...n: number[]) => new Uint8Array(n);
    const s = await open((b) =>
      b
        .commit('base', {
          files: { 'bin.dat': bytes(1, 0, 2), 'latin.txt': bytes(0x63, 0x61, 0x66, 0xe9, 0x0a) },
        })
        .branch('feature', { checkout: true })
        .commit('f', {
          files: { 'bin.dat': bytes(1, 0, 3), 'latin.txt': bytes(0x66, 0xe9, 0x65, 0x0a) },
        })
        .checkout('main')
        .commit('m', {
          files: { 'bin.dat': bytes(1, 0, 4), 'latin.txt': bytes(0x6d, 0xe9, 0x6d, 0x0a) },
        }),
    );
    await mergeFeature(s);
    expectErr(await s.rw.conflicts.parse(s.session, 'bin.dat'), 'PreconditionFailed');
    expectErr(await s.rw.conflicts.parse(s.session, 'latin.txt'), 'PreconditionFailed');
    expectOk(await s.rw.conflicts.resolve(s.session, 'bin.dat', { kind: 'theirs' }));
    const taken = await readFile(join(s.repo.path, 'bin.dat'));
    expect([...taken]).toEqual([1, 0, 3]);
  });

  it.skipIf(isOs('win32'))('refuses to write through a symlinked directory', async () => {
    const s = await open((b) =>
      b
        .commit('base', { files: { 'dir/file.txt': 'base\n' } })
        .branch('feature', { checkout: true })
        .commit('f', { files: { 'dir/file.txt': 'feature\n' } })
        .checkout('main')
        .commit('m', { files: { 'dir/file.txt': 'main\n' } }),
    );
    await mergeFeature(s);
    const outside = join(s.repo.path, '..', `outside-${String(Date.now())}`);
    await mkdir(outside, { recursive: true });
    // Replace the directory with a link to elsewhere.
    await rm(join(s.repo.path, 'dir'), { recursive: true, force: true });
    await symlink(outside, join(s.repo.path, 'dir'));
    const r = await s.rw.conflicts.resolve(s.session, 'dir/file.txt', { kind: 'text', text: 'y' });
    expectErr(r, 'InvalidArgument');
    await expect(readFile(join(outside, 'file.txt'), 'utf8')).rejects.toThrow();
  });
});

describe('banner watch', () => {
  it('reports the banner now and after each change, once per distinct banner', async () => {
    const s = await open(clash);
    const seen: OperationBanner[] = [];
    const watch = s.rw.operationState.watch(s.session, (b) => seen.push(b));
    await expect.poll(() => seen.length).toBe(1);
    expect(seen[0]?.kind).toBe('none');
    await mergeFeature(s);
    await expect.poll(() => seen.at(-1)?.kind).toBe('merge');
    expectOk(await s.rw.merge.abort(s.session));
    await expect.poll(() => seen.at(-1)?.kind).toBe('none');
    watch.release();
    watch.release();
    const count = seen.length;
    await mergeFeature(s);
    await new Promise((r) => setTimeout(r, 50));
    expect(seen.length).toBe(count);
  });
});
