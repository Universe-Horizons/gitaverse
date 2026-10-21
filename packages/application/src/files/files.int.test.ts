/**
 * Working files on real repositories: save-and-stage with undo/redo compared to
 * `observableState`, dirty/clean/ignored/new files, encodings and line endings, stale-write
 * detection, path-escape and symlink protection, merge-conflict resolution, lock handling and
 * cancellation.
 */
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rm, symlink, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { nodeFileSystem, openLocalStack, type LocalStack } from '@git-averse/application-testing';
import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';

import { expectErr, expectOk, roundTrip } from '../local/__fixtures__/checks.js';

import { registerWorkingFileHandlers } from './register.js';
import { WorkingFileService } from './service.js';
import type { WriteFileOptions } from './types.js';

let env: IsolatedGitEnv;
let tmp: string;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  tmp = await mkdtemp(join(tmpdir(), 'git-averse-files-'));
});
afterAll(async () => {
  await rm(tmp, { recursive: true, force: true });
  await env.dispose();
});

const stacks: LocalStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

type Builder = ReturnType<typeof RepoFixture.in>;

interface Rig extends LocalStack {
  readonly files: WorkingFileService;
}

async function open(build?: (b: Builder) => Builder): Promise<Rig> {
  const base = RepoFixture.in(env).commit('a', {
    files: {
      'README.md': 'hello\n',
      'src/app.ts': 'one\ntwo\nthree\n',
      'win.txt': 'a\r\nb\r\n',
      '.gitignore': 'ignored.log\nbuild/\n',
      'ünï/файл 😀.txt': 'unicode\n',
    },
  });
  const stack = await openLocalStack(build === undefined ? base : build(base));
  stacks.push(stack);
  registerWorkingFileHandlers(stack.registry, { fs: nodeFileSystem });
  const files = new WorkingFileService({ executor: stack.executor, fs: nodeFileSystem });
  return Object.assign(stack, { files });
}

const text = (s: Rig, rel: string) => readFile(join(s.repo.path, rel), 'utf8');
const put = (s: Rig, rel: string, content: string | Uint8Array) =>
  writeFile(join(s.repo.path, rel), content);
const utf8: WriteFileOptions = { encoding: 'utf-8', eol: 'keep' };
const staged = { ...utf8, stage: true } as const;

describe('save and stage', () => {
  it('stages the file, status shows it staged, undo and redo restore index and content', async () => {
    const s = await open();
    const r = await roundTrip(
      s,
      () => s.files.write(s.session, 'src/app.ts', 'one\nTWO\nthree\n', staged),
      {
        afterRun: async () => {
          expect(await text(s, 'src/app.ts')).toBe('one\nTWO\nthree\n');
        },
        afterUndo: async () => {
          expect(await text(s, 'src/app.ts')).toBe('one\ntwo\nthree\n');
        },
      },
    );
    expect(r.value).toMatchObject({ staged: true, changed: true, created: false });
    const status = await s.engine.status.status(s.session.info, { untracked: 'all' });
    expect(expectOk(status).entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
      ['src/app.ts', 'M', '.'],
    ]);
  });

  it('shows the file as staged in status right after the save', async () => {
    const s = await open();
    expectOk(await s.files.write(s.session, 'README.md', 'changed\n', staged));
    const entries = expectOk(
      await s.engine.status.status(s.session.info, { untracked: 'all' }),
    ).entries;
    expect(entries.map((e) => [e.path, e.index, e.worktree])).toEqual([['README.md', 'M', '.']]);
  });

  it.skipIf(isOs('win32'))(
    'stages only the named file when its name looks like a pathspec pattern or an option',
    async () => {
      const s = await open();
      await put(s, 'src/app.ts', 'dirty\n');
      expectOk(await s.files.write(s.session, 'src/*.ts', 'star\n', staged));
      expectOk(await s.files.write(s.session, '-n', 'dash\n', staged));
      const entries = expectOk(
        await s.engine.status.status(s.session.info, { untracked: 'all' }),
      ).entries;
      expect(entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
        ['-n', 'A', '.'],
        ['src/*.ts', 'A', '.'],
        ['src/app.ts', '.', 'M'],
      ]);
    },
  );

  it('saves without staging: the change stays in the worktree and undo restores it', async () => {
    const s = await open();
    await roundTrip(s, () => s.files.write(s.session, 'README.md', 'edited\n', utf8), {
      changes: true,
      afterUndo: async () => {
        expect(await text(s, 'README.md')).toBe('hello\n');
      },
    });
    const entries = expectOk(
      await s.engine.status.status(s.session.info, { untracked: 'all' }),
    ).entries;
    expect(entries.map((e) => [e.path, e.index, e.worktree])).toEqual([['README.md', '.', 'M']]);
  });

  it('restores uncommitted edits made before the save byte for byte (dirty backup)', async () => {
    const s = await open();
    await put(s, 'src/app.ts', 'one\nlocal edit\nthree\n');
    const before = await s.state();
    expectOk(await s.files.write(s.session, 'src/app.ts', 'completely new\n', staged));
    expectOk(await s.undo());
    expect(await text(s, 'src/app.ts')).toBe('one\nlocal edit\nthree\n');
    expect(await s.state()).toEqual(before);
    const status = expectOk(await s.engine.status.status(s.session.info, { untracked: 'all' }));
    expect(status.entries.map((e) => [e.path, e.index, e.worktree])).toEqual([
      ['src/app.ts', '.', 'M'],
    ]);
    expectOk(await s.redo());
    expect(await text(s, 'src/app.ts')).toBe('completely new\n');
  });

  it('keeps a file that was staged before the save in its earlier state on undo', async () => {
    const s = await open();
    await put(s, 'README.md', 'staged version\n');
    await s.repo.git(['add', '--', 'README.md']);
    await put(s, 'README.md', 'staged version\nplus unstaged\n');
    const before = await s.state();
    expectOk(await s.files.write(s.session, 'README.md', 'final\n', staged));
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
    expect(await text(s, 'README.md')).toBe('staged version\nplus unstaged\n');
  });

  it('creates a new file in new directories; undo removes the file and the directories', async () => {
    const s = await open();
    await roundTrip(s, () => s.files.write(s.session, 'new/deep/dir/note.md', '# hi\n', staged), {
      afterRun: () => {
        expect(existsSync(join(s.repo.path, 'new/deep/dir/note.md'))).toBe(true);
      },
      afterUndo: () => {
        expect(existsSync(join(s.repo.path, 'new'))).toBe(false);
      },
    });
  });

  it('creates a file without staging it: it shows as untracked and undo removes it', async () => {
    const s = await open();
    await roundTrip(s, () => s.files.write(s.session, 'scratch.txt', 'x\n', utf8), {
      // `observableState` does not cover untracked files, so the disk is checked instead.
      changes: false,
      afterRun: () => {
        expect(existsSync(join(s.repo.path, 'scratch.txt'))).toBe(true);
      },
      afterUndo: () => {
        expect(existsSync(join(s.repo.path, 'scratch.txt'))).toBe(false);
      },
    });
  });

  it('writes a file that is ignored and restores its previous content on undo', async () => {
    const s = await open();
    await put(s, 'ignored.log', 'old log\n');
    expectOk(await s.files.write(s.session, 'ignored.log', 'new log\n', utf8));
    expect(await text(s, 'ignored.log')).toBe('new log\n');
    expectOk(await s.undo());
    expect(await text(s, 'ignored.log')).toBe('old log\n');
    expectOk(await s.redo());
    expect(await text(s, 'ignored.log')).toBe('new log\n');
  });

  it('works for names with spaces and unicode', async () => {
    const s = await open();
    await roundTrip(s, () => s.files.write(s.session, 'ünï/файл 😀.txt', 'ünï ✓\n', staged));
    expect(await text(s, 'ünï/файл 😀.txt')).toBe('ünï ✓\n');
  });

  it('accepts an absolute path inside the worktree', async () => {
    const s = await open();
    const r = expectOk(await s.files.write(s.session, s.abs('README.md'), 'abs\n', utf8));
    expect(r.value.path).toBe('README.md');
    expect(await text(s, 'README.md')).toBe('abs\n');
  });

  it('is journaled as one entry with the command type and the content', async () => {
    const s = await open();
    const r = expectOk(await s.files.write(s.session, 'README.md', 'journal me\n', staged));
    expect(r.journalEntryId).toBeDefined();
    const entry = s.journal.entries(s.session).find((e) => e.id === r.journalEntryId);
    expect(entry).toMatchObject({ type: 'file.write', status: 'done' });
    expect(entry?.params).toMatchObject({
      path: 'README.md',
      content: 'journal me\n',
      stage: true,
    });
    expect(entry?.touches).toEqual(['worktree', 'index']);
  });

  it('a save of identical bytes is a no-op that still undoes cleanly', async () => {
    const s = await open();
    const before = await s.state();
    const r = expectOk(await s.files.write(s.session, 'README.md', 'hello\n', staged));
    expect(r.value.changed).toBe(false);
    expect(await s.state()).toEqual(before);
    expectOk(await s.undo());
    expect(await s.state()).toEqual(before);
  });

  it('keeps the undo chain consistent over several saves', async () => {
    const s = await open();
    const s0 = await s.state();
    expectOk(await s.files.write(s.session, 'README.md', 'one\n', staged));
    const s1 = await s.state();
    expectOk(await s.files.write(s.session, 'README.md', 'two\n', staged));
    const s2 = await s.state();
    expectOk(await s.files.write(s.session, 'src/app.ts', 'three\n', utf8));
    expectOk(await s.undo());
    expect(await s.state()).toEqual(s2);
    expectOk(await s.undo());
    expect(await s.state()).toEqual(s1);
    expectOk(await s.undo());
    expect(await s.state()).toEqual(s0);
    for (let i = 0; i < 3; i++) expectOk(await s.redo());
    expect(await text(s, 'README.md')).toBe('two\n');
    expect(await text(s, 'src/app.ts')).toBe('three\n');
  });

  it('saves and undoes a 3 MB file', async () => {
    const s = await open();
    const big = 'abcdefghijklmnopqrstuvwxyz0123456789\n'.repeat(80_000);
    await roundTrip(s, () => s.files.write(s.session, 'src/app.ts', big, staged), {
      afterRun: async () => {
        expect(await text(s, 'src/app.ts')).toHaveLength(big.length);
      },
    });
  });
});

describe('encodings and line endings', () => {
  it('round-trips CRLF content: read, edit one line, save with the same endings', async () => {
    const s = await open();
    const f = expectOk(await s.files.read(s.session, 'win.txt'));
    expect(f).toMatchObject({ content: 'a\r\nb\r\n', eol: 'crlf', encoding: 'utf-8' });
    const edited = f.content.replace('b', 'B');
    expectOk(await s.files.write(s.session, 'win.txt', edited, { ...utf8, stage: true }));
    expect((await readFile(join(s.repo.path, 'win.txt'))).toString('latin1')).toBe('a\r\nB\r\n');
  });

  it('converts endings on save', async () => {
    const s = await open();
    expectOk(
      await s.files.write(s.session, 'win.txt', 'a\nb\n', { encoding: 'utf-8', eol: 'crlf' }),
    );
    expect((await readFile(join(s.repo.path, 'win.txt'))).toString('latin1')).toBe('a\r\nb\r\n');
    expectOk(
      await s.files.write(s.session, 'win.txt', 'a\r\nb\r\n', { encoding: 'utf-8', eol: 'lf' }),
    );
    expect((await readFile(join(s.repo.path, 'win.txt'))).toString('latin1')).toBe('a\nb\n');
  });

  it('preserves a UTF-16LE file with BOM through read and save', async () => {
    const s = await open();
    const bytes = Buffer.concat([
      Buffer.from([0xff, 0xfe]),
      Buffer.from('héllo wörld\n', 'utf16le'),
    ]);
    await put(s, 'u16.txt', bytes);
    const f = expectOk(await s.files.read(s.session, 'u16.txt'));
    expect(f).toMatchObject({ encoding: 'utf-16le', bom: true, content: 'héllo wörld\n' });
    expectOk(
      await s.files.write(s.session, 'u16.txt', f.content, {
        encoding: 'utf-16le',
        eol: 'keep',
        bom: f.bom,
      }),
    );
    expect(Buffer.compare(await readFile(join(s.repo.path, 'u16.txt')), bytes)).toBe(0);
  });

  it('preserves a UTF-8 BOM and a latin1 file', async () => {
    const s = await open();
    const withBom = Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from('bom\n')]);
    const latin = Buffer.from([0x63, 0x61, 0x66, 0xe9, 0x0a]);
    await put(s, 'bom.txt', withBom);
    await put(s, 'latin.txt', latin);
    for (const [rel, original] of [
      ['bom.txt', withBom],
      ['latin.txt', latin],
    ] as const) {
      const f = expectOk(await s.files.read(s.session, rel));
      expectOk(
        await s.files.write(s.session, rel, f.content, {
          encoding: f.encoding as 'utf-8' | 'latin1',
          eol: 'keep',
          bom: f.bom,
        }),
      );
      expect(Buffer.compare(await readFile(join(s.repo.path, rel)), original), rel).toBe(0);
    }
  });

  it('refuses to save characters the file encoding cannot hold, leaving the file alone', async () => {
    const s = await open();
    await put(s, 'latin.txt', Buffer.from([0x63, 0x61, 0x66, 0xe9, 0x0a]));
    const before = await s.state();
    expectErr(
      await s.files.write(s.session, 'latin.txt', 'café 日本\n', {
        encoding: 'latin1',
        eol: 'keep',
      }),
      'InvalidArgument',
    );
    expect((await readFile(join(s.repo.path, 'latin.txt'))).length).toBe(5);
    expect(await s.state()).toEqual(before);
  });

  it('reads binary files as binary', async () => {
    const s = await open();
    await put(s, 'blob.bin', Buffer.from([0x89, 0x50, 0x4e, 0x47, 0, 0, 0, 1, 2, 3]));
    expect(expectOk(await s.files.read(s.session, 'blob.bin'))).toMatchObject({
      binary: true,
      content: '',
    });
  });
});

describe('stale-write detection', () => {
  it('refuses to overwrite a file changed on disk since it was read', async () => {
    const s = await open();
    const f = expectOk(await s.files.read(s.session, 'README.md'));
    await put(s, 'README.md', 'someone else was here\n');
    await utimes(join(s.repo.path, 'README.md'), new Date(), new Date(Date.now() + 5000));
    const e = expectErr(
      await s.files.write(s.session, 'README.md', 'mine\n', { ...staged, expected: f.version }),
      'Stale',
    );
    expect(e.details).toMatchObject({ what: 'modified' });
    expect(await text(s, 'README.md')).toBe('someone else was here\n');
    expect(s.journal.entries(s.session)).toEqual([]);
    expect(expectOk(await s.files.changedSince(s.session, 'README.md', f.version))).toBe(
      'modified',
    );
  });

  it('accepts the save when the version still matches, and chains versions', async () => {
    const s = await open();
    const f = expectOk(await s.files.read(s.session, 'README.md'));
    const w1 = expectOk(
      await s.files.write(s.session, 'README.md', 'v1\n', { ...utf8, expected: f.version }),
    );
    expect(expectOk(await s.files.changedSince(s.session, 'README.md', w1.value.version))).toBe(
      'unchanged',
    );
    expectOk(
      await s.files.write(s.session, 'README.md', 'v2\n', {
        ...utf8,
        expected: w1.value.version,
      }),
    );
    expectErr(
      await s.files.write(s.session, 'README.md', 'v3\n', { ...utf8, expected: w1.value.version }),
      'Stale',
    );
  });

  it('reports deletion and creation', async () => {
    const s = await open();
    const f = expectOk(await s.files.read(s.session, 'README.md'));
    await rm(join(s.repo.path, 'README.md'));
    expect(expectOk(await s.files.changedSince(s.session, 'README.md', f.version))).toBe('deleted');
    expect(
      expectErr(
        await s.files.write(s.session, 'README.md', 'x', { ...utf8, expected: f.version }),
        'Stale',
      ).details,
    ).toMatchObject({ what: 'deleted' });
    expect(expectOk(await s.files.changedSince(s.session, 'fresh.txt', null))).toBe('unchanged');
    await put(s, 'fresh.txt', 'x');
    expect(expectOk(await s.files.changedSince(s.session, 'fresh.txt', null))).toBe('created');
    expectErr(
      await s.files.write(s.session, 'fresh.txt', 'y', { ...utf8, expected: null }),
      'Stale',
    );
  });
});

describe('undo and redo refusals', () => {
  it('refuses to undo over an edit made after the save and changes nothing', async () => {
    const s = await open();
    expectOk(await s.files.write(s.session, 'README.md', 'saved\n', staged));
    await put(s, 'README.md', 'edited after\n');
    const e = expectErr(await s.undo(), 'UndoConflict');
    expect(e.details).toMatchObject({ what: 'file' });
    expect(await text(s, 'README.md')).toBe('edited after\n');
    const idx = (await s.state()).index.join('\n');
    expect(idx).toContain('README.md');
  });

  it('refuses to undo when the index changed after the save', async () => {
    const s = await open();
    expectOk(await s.files.write(s.session, 'README.md', 'saved\n', staged));
    await put(s, 'src/app.ts', 'other\n');
    await s.repo.git(['add', '--', 'src/app.ts']);
    expectErr(await s.undo(), 'UndoConflict');
    expect(await text(s, 'README.md')).toBe('saved\n');
  });

  it('refuses to undo when HEAD moved after the save', async () => {
    const s = await open();
    expectOk(await s.files.write(s.session, 'README.md', 'saved\n', utf8));
    await s.repo.git(['commit', '-q', '-am', 'external commit']);
    expectErr(await s.undo(), 'UndoConflict');
    expect(await text(s, 'README.md')).toBe('saved\n');
  });

  it('refuses to redo over an edit made between undo and redo', async () => {
    const s = await open();
    expectOk(await s.files.write(s.session, 'README.md', 'saved\n', utf8));
    expectOk(await s.undo());
    await put(s, 'README.md', 'mine meanwhile\n');
    expectErr(await s.redo(), 'UndoConflict');
    expect(await text(s, 'README.md')).toBe('mine meanwhile\n');
  });
});

describe('path protection', () => {
  it('refuses traversal and outside paths on read and write', async () => {
    const s = await open();
    for (const p of ['../outside.txt', 'src/../../x', '/etc/hosts', 'src/../..']) {
      expectErr(await s.files.read(s.session, p), 'InvalidArgument');
      expectErr(await s.files.write(s.session, p, 'x', utf8), 'InvalidArgument');
    }
    expect(s.journal.entries(s.session)).toEqual([]);
  });

  it('refuses anything inside .git (hooks, config) and directories', async () => {
    const s = await open();
    for (const p of ['.git/hooks/pre-commit', '.git/config', '.GIT/config', 'src/']) {
      expectErr(
        await s.files.write(s.session, p, '#!/bin/sh\necho pwned\n', utf8),
        'InvalidArgument',
      );
    }
    expectErr(await s.files.read(s.session, '.git/config'), 'InvalidArgument');
    expect(existsSync(join(s.repo.gitDir, 'hooks', 'pre-commit'))).toBe(false);
    expectErr(await s.files.write(s.session, 'src', 'x', utf8), 'InvalidArgument');
  });

  describe.skipIf(isOs('win32'))('symbolic links', () => {
    it('does not write through a file symlink that points outside the worktree', async () => {
      const s = await open();
      const outside = join(tmp, `outside-${String(Date.now())}.txt`);
      await writeFile(outside, 'precious\n');
      await symlink(outside, join(s.repo.path, 'evil.txt'));
      expectErr(await s.files.write(s.session, 'evil.txt', 'pwn\n', utf8), 'InvalidArgument');
      expectErr(await s.files.read(s.session, 'evil.txt'), 'InvalidArgument');
      expect(await readFile(outside, 'utf8')).toBe('precious\n');
      await rm(outside);
    });

    it('does not create files through a directory symlink that points outside', async () => {
      const s = await open();
      const outsideDir = join(tmp, `outdir-${String(Date.now())}`);
      await mkdir(outsideDir);
      await symlink(outsideDir, join(s.repo.path, 'linked-dir'));
      expectErr(
        await s.files.write(s.session, 'linked-dir/new.txt', 'pwn\n', utf8),
        'InvalidArgument',
      );
      expectErr(
        await s.files.write(s.session, 'linked-dir/sub/new.txt', 'pwn\n', utf8),
        'InvalidArgument',
      );
      expect(existsSync(join(outsideDir, 'new.txt'))).toBe(false);
      expect(existsSync(join(outsideDir, 'sub'))).toBe(false);
      await rm(outsideDir, { recursive: true });
    });

    it('refuses to write a link inside the worktree but reads it as a link', async () => {
      const s = await open();
      await symlink('README.md', join(s.repo.path, 'link.md'));
      expectErr(await s.files.write(s.session, 'link.md', 'x\n', utf8), 'InvalidArgument');
      const f = expectOk(await s.files.read(s.session, 'link.md'));
      expect(f).toMatchObject({ content: 'hello\n', symlink: true });
      expect(await text(s, 'README.md')).toBe('hello\n');
    });

    it.skipIf(!isOs('linux'))(
      'treats a link whose name differs from its target only in case as a link',
      async () => {
        const s = await open();
        await symlink('README.md', join(s.repo.path, 'readme.md'));
        expectErr(await s.files.write(s.session, 'readme.md', 'x\n', utf8), 'InvalidArgument');
        expect(expectOk(await s.files.read(s.session, 'readme.md')).symlink).toBe(true);
        expect(await text(s, 'README.md')).toBe('hello\n');
      },
    );

    it('refuses a dangling link', async () => {
      const s = await open();
      await symlink(join(tmp, 'does-not-exist'), join(s.repo.path, 'dangling.txt'));
      expectErr(await s.files.write(s.session, 'dangling.txt', 'x\n', utf8), 'InvalidArgument');
    });
  });
});

describe('merge conflicts', () => {
  it('resolves a conflicted file and stages it during the merge', async () => {
    const s = await open((b) => b.conflict());
    const f = expectOk(await s.files.read(s.session, 'conflict.txt'));
    expect(f.content).toContain('<<<<<<<');
    const resolved = 'line 1\nresolved\nline 3\n';
    const r = expectOk(await s.files.write(s.session, 'conflict.txt', resolved, staged));
    expect(r.value.staged).toBe(true);
    const idx = (await s.state()).index.filter((l) => l.endsWith('\tconflict.txt'));
    expect(idx).toHaveLength(1);
    expect(idx[0]).toMatch(/ 0\tconflict\.txt$/);
    expect(await text(s, 'conflict.txt')).toBe(resolved);
  });

  it('does not offer undo while the merge is still in progress and keeps the saved content', async () => {
    const s = await open((b) => b.conflict());
    expectOk(await s.files.write(s.session, 'conflict.txt', 'resolved\n', staged));
    expectErr(await s.undo(), 'OperationInProgress');
    expect(await text(s, 'conflict.txt')).toBe('resolved\n');
  });
});

describe('locks and cancellation', () => {
  it('reports a stale index.lock when staging and leaves the file alone', async () => {
    const s = await open();
    await writeFile(join(s.repo.gitDir, 'index.lock'), '');
    expectErr(await s.files.write(s.session, 'README.md', 'x\n', staged), 'IndexLocked');
    expect(await text(s, 'README.md')).toBe('hello\n');
    await rm(join(s.repo.gitDir, 'index.lock'));
    expectOk(await s.files.write(s.session, 'README.md', 'x\n', staged));
  });

  it('does not run when cancelled before the lock is taken', async () => {
    const s = await open();
    const ctl = new AbortController();
    ctl.abort();
    expectErr(
      await s.files.write(s.session, 'README.md', 'x\n', utf8, { signal: ctl.signal }),
      'Cancelled',
    );
    expect(await text(s, 'README.md')).toBe('hello\n');
  });

  it('serialises concurrent saves: each is its own undo step and no content is lost', async () => {
    const s = await open();
    const results = await Promise.all(
      Array.from({ length: 8 }, (_, i) =>
        s.files.write(s.session, `parallel/f${String(i)}.txt`, `content ${String(i)}\n`, staged),
      ),
    );
    for (const r of results) expectOk(r);
    for (let i = 0; i < 8; i++) {
      expect(await text(s, `parallel/f${String(i)}.txt`)).toBe(`content ${String(i)}\n`);
    }
    expect(s.journal.entries(s.session)).toHaveLength(8);
    for (let i = 0; i < 8; i++) expectOk(await s.undo());
    expect(existsSync(join(s.repo.path, 'parallel'))).toBe(false);
  });

  it('reads while a save is in flight without ever seeing partial content', async () => {
    const s = await open();
    const big = 'x'.repeat(2_000_000);
    const write = s.files.write(s.session, 'src/app.ts', big, utf8);
    const seen: number[] = [];
    for (let i = 0; i < 20; i++) {
      const f = await s.files.read(s.session, 'src/app.ts');
      if (f.ok) seen.push(f.value.content.length);
    }
    expectOk(await write);
    for (const n of seen) expect([14, big.length]).toContain(n);
  });
});

describe.skipIf(isOs('win32'))('special files', () => {
  it('never opens a FIFO: reading and saving are refused instead of hanging', async () => {
    const s = await open();
    execFileSync('mkfifo', [join(s.repo.path, 'pipe')]);
    expectErr(await s.files.read(s.session, 'pipe'), 'InvalidArgument');
    expectErr(await s.files.write(s.session, 'pipe', 'x\n', utf8), 'InvalidArgument');
    expectErr(await s.files.version(s.session, 'pipe'), 'InvalidArgument');
  });
});
