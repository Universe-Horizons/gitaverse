/**
 * Staging, discard and restore commands on real repositories, each with undo/redo compared to
 * `observableState` (untracked and ignored files, which the state does not cover, are checked on
 * disk).
 */
import { existsSync } from 'node:fs';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { openLocalStack, type LocalStack } from '@git-averse/application-testing';
import { unsafeRepoRelativePath, type HunkSelection } from '@git-averse/domain';
import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
} from '@git-averse/git-fixtures';

import { expectErr, expectOk, roundTrip } from './__fixtures__/checks.js';

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const stacks: LocalStack[] = [];
afterEach(async () => {
  for (const s of stacks.splice(0)) await s.dispose();
});

const lines = (n: number, tag = 'line'): string =>
  Array.from({ length: n }, (_, i) => `${tag} ${String(i + 1)}`).join('\n') + '\n';

async function open(
  build?: (b: ReturnType<typeof RepoFixture.in>) => ReturnType<typeof RepoFixture.in>,
) {
  const base = RepoFixture.in(env).commit('a', {
    files: {
      'README.md': 'hello\n',
      'src/app.ts': lines(20),
      'docs/with space.md': 'spaced\n',
      'ünïcødé/файл.txt': 'unicode\n',
    },
  });
  const s = await openLocalStack(build === undefined ? base : build(base));
  stacks.push(s);
  return s;
}

const read = (s: LocalStack, rel: string) => readFile(join(s.repo.path, rel), 'utf8');
const write = (s: LocalStack, rel: string, text: string) => writeFile(join(s.repo.path, rel), text);

function sel(path: string, hunks: HunkSelection['hunks']): HunkSelection {
  return { path: unsafeRepoRelativePath(path), hunks };
}

describe('stage / unstage', () => {
  it('stages and unstages files with spaces and unicode names; undo and redo restore the index', async () => {
    const s = await open();
    await write(s, 'docs/with space.md', 'changed\n');
    await write(s, 'ünïcødé/файл.txt', 'changed too\n');
    await roundTrip(s, () =>
      s.services.staging.stage(s.session, ['docs/with space.md', 'ünïcødé/файл.txt']),
    );
    await roundTrip(s, () => s.services.staging.unstage(s.session, 'all'));
  });

  it('accepts absolute paths inside the worktree and refuses paths outside', async () => {
    const s = await open();
    await write(s, 'README.md', 'changed\n');
    expectOk(await s.services.staging.stage(s.session, [s.abs('README.md')]));
    expect((await s.state()).index.some((l) => l.endsWith('\tREADME.md'))).toBe(true);
    expectErr(await s.services.staging.stage(s.session, ['/etc/passwd']), 'InvalidArgument');
    expectErr(await s.services.staging.stage(s.session, ['../outside']), 'InvalidArgument');
  });

  it('stages everything with a new file, then unstages before the first commit', async () => {
    const s = await openLocalStack(RepoFixture.in(env).files({ 'new.txt': 'x\n', 'b.txt': 'y\n' }));
    stacks.push(s);
    await roundTrip(s, () => s.services.staging.stage(s.session, 'all'));
    await roundTrip(s, () => s.services.staging.unstage(s.session, ['new.txt']));
  });

  it('stages and unstages selected lines of a hunk', async () => {
    const s = await open();
    const original = lines(20).split('\n');
    original[2] = 'changed 3';
    original[3] = 'changed 4';
    await write(s, 'src/app.ts', original.join('\n'));
    const diff = expectOk(
      await s.engine.diff.file(
        s.session.info,
        { kind: 'worktree' },
        unsafeRepoRelativePath('src/app.ts'),
        {},
      ),
    );
    const hunk = diff.hunks[0];
    expect(hunk).toBeDefined();
    const firstAdd = hunk?.lines.findIndex((l) => l.kind === 'add') ?? -1;
    const firstDel = hunk?.lines.findIndex((l) => l.kind === 'del') ?? -1;
    const { after } = await roundTrip(s, () =>
      s.services.staging.stageHunks(
        s.session,
        sel('src/app.ts', [{ index: 0, lines: [firstDel, firstAdd] }]),
      ),
    );
    const staged = after.index.find((l) => l.endsWith('\tsrc/app.ts'));
    expect(staged).toBeDefined();
    // One line staged, the other still unstaged.
    const cached = expectOk(
      await s.engine.diff.file(
        s.session.info,
        { kind: 'index' },
        unsafeRepoRelativePath('src/app.ts'),
        {},
      ),
    );
    expect(
      cached.hunks.flatMap((h) => h.lines.filter((l) => l.kind === 'add').map((l) => l.text)),
    ).toEqual(['changed 3']);
    await roundTrip(s, () =>
      s.services.staging.unstageHunks(s.session, sel('src/app.ts', [{ index: 0 }])),
    );
  });

  it('refuses a selection that no longer matches the diff', async () => {
    const s = await open();
    const r = await s.services.staging.stageHunks(s.session, sel('src/app.ts', [{ index: 0 }]));
    expectErr(r, 'PreconditionFailed');
    expect(s.journal.entries(s.session)).toHaveLength(0);
  });

  it('applies a raw patch to the index and the worktree; undo reverses it', async () => {
    const s = await open();
    await write(s, 'README.md', 'patched\n');
    const patch = new TextDecoder().decode((await s.repo.git(['diff', '--', 'README.md'])).stdout);
    await write(s, 'README.md', 'hello\n');
    await roundTrip(s, () =>
      s.services.staging.applyPatch(s.session, patch, { index: true, worktree: true }),
    );
    expect(await read(s, 'README.md')).toBe('patched\n');
    await roundTrip(s, () =>
      s.services.staging.applyPatch(s.session, patch, {
        index: true,
        worktree: false,
        reverse: true,
      }),
    );
  });
});

describe('discard', () => {
  it('discards tracked changes; undo restores them from the backup', async () => {
    const s = await open();
    await write(s, 'README.md', 'precious work\n');
    await roundTrip(s, () => s.services.staging.discard(s.session, ['README.md']), {
      afterRun: async () => {
        expect(await read(s, 'README.md')).toBe('hello\n');
      },
      afterUndo: async () => {
        expect(await read(s, 'README.md')).toBe('precious work\n');
      },
    });
  });

  it('discards staged and unstaged changes with `staged`', async () => {
    const s = await open();
    await write(s, 'README.md', 'staged\n');
    await s.repo.git(['add', 'README.md']);
    await write(s, 'README.md', 'staged and more\n');
    await roundTrip(
      s,
      () => s.services.staging.discard(s.session, ['README.md'], { staged: true }),
      {
        afterUndo: async () => {
          expect(await read(s, 'README.md')).toBe('staged and more\n');
        },
      },
    );
  });

  it('deletes untracked and ignored files; undo brings them back', async () => {
    const s = await open((b) =>
      b
        .commit('ignore', { files: { '.gitignore': '*.log\n' } })
        .files({ 'scratch/new file.txt': 'draft\n', 'debug.log': 'log\n' }),
    );
    await roundTrip(
      s,
      () =>
        s.services.staging.discard(s.session, ['scratch', 'debug.log'], {
          untracked: true,
          ignored: true,
        }),
      {
        changes: false,
        afterRun: () => {
          expect(existsSync(s.abs('scratch/new file.txt'))).toBe(false);
          expect(existsSync(s.abs('debug.log'))).toBe(false);
        },
        afterUndo: async () => {
          expect(await read(s, 'scratch/new file.txt')).toBe('draft\n');
          expect(await read(s, 'debug.log')).toBe('log\n');
        },
      },
    );
  });

  it('keeps ignored files unless asked', async () => {
    const s = await open((b) =>
      b
        .commit('ignore', { files: { '.gitignore': '*.log\n' } })
        .files({ 'debug.log': 'log\n', 'u.txt': 'u\n' }),
    );
    expectOk(await s.services.staging.discard(s.session, 'all', { untracked: true }));
    expect(existsSync(s.abs('debug.log'))).toBe(true);
    expect(existsSync(s.abs('u.txt'))).toBe(false);
    expectOk(await s.undo());
    expect(await read(s, 'u.txt')).toBe('u\n');
  });

  it('discards selected lines only; undo restores the file', async () => {
    const s = await open();
    const edited = lines(20).split('\n');
    edited[0] = 'first changed';
    edited[15] = 'sixteenth changed';
    await write(s, 'src/app.ts', edited.join('\n'));
    const before = await read(s, 'src/app.ts');
    await roundTrip(
      s,
      () =>
        s.services.staging.discardHunks(s.session, sel('src/app.ts', [{ index: 0 }]), {
          context: 3,
        }),
      {
        afterRun: async () => {
          const now = await read(s, 'src/app.ts');
          expect(now).not.toContain('first changed');
          expect(now).toContain('sixteenth changed');
        },
        afterUndo: async () => {
          expect(await read(s, 'src/app.ts')).toBe(before);
        },
      },
    );
  });

  it('discards a CRLF file and restores its bytes exactly', async () => {
    const s = await open((b) =>
      b.commit('crlf', { files: { 'win.txt': 'one\r\ntwo\r\nthree\r\n' } }),
    );
    const original = await read(s, 'win.txt');
    expect(original).toContain('\r\n');
    await write(s, 'win.txt', 'one\r\nTWO\r\nthree\r\n');
    await roundTrip(s, () => s.services.staging.discard(s.session, ['win.txt']), {
      afterRun: async () => {
        expect(await read(s, 'win.txt')).toBe(original);
      },
      afterUndo: async () => {
        expect(await read(s, 'win.txt')).toBe('one\r\nTWO\r\nthree\r\n');
      },
    });
  });

  it('cleans untracked files; undo restores them', async () => {
    const s = await open((b) => b.files({ 'tmp/a.txt': 'a\n', 'b.txt': 'b\n' }));
    const r = await roundTrip(s, () => s.services.staging.clean(s.session), {
      changes: false,
      afterRun: () => {
        expect(existsSync(s.abs('b.txt'))).toBe(false);
      },
      afterUndo: async () => {
        expect(await read(s, 'tmp/a.txt')).toBe('a\n');
      },
    });
    expect([...r.value].sort()).toEqual(['b.txt', 'tmp']);
  });

  it('refuses while another process holds index.lock', async () => {
    const s = await open();
    await write(s, 'README.md', 'x\n');
    await writeFile(join(s.repo.gitDir, 'index.lock'), '');
    expectErr(await s.services.staging.stage(s.session, ['README.md']), 'IndexLocked');
    expectErr(await s.services.staging.discard(s.session, ['README.md']), 'IndexLocked');
    expect(await read(s, 'README.md')).toBe('x\n');
  });
});

describe('restore and revert from a commit', () => {
  it('restores files as they were in an older commit; undo restores index and worktree', async () => {
    const s = await open((b) =>
      b.commit('b', { files: { 'README.md': 'second\n', 'added.txt': 'new\n' } }),
    );
    await write(s, 'src/app.ts', 'dirty before\n');
    await roundTrip(
      s,
      () =>
        s.services.staging.restoreFromCommit(s.session, s.repo.oid('a') as never, [
          'README.md',
          'src/app.ts',
        ]),
      {
        afterRun: async () => {
          expect(await read(s, 'README.md')).toBe('hello\n');
        },
        afterUndo: async () => {
          expect(await read(s, 'README.md')).toBe('second\n');
          expect(await read(s, 'src/app.ts')).toBe('dirty before\n');
        },
      },
    );
  });

  it('reverts selected lines of a commit into the worktree (and the index)', async () => {
    const s = await open((b) => {
      const edited = lines(20).split('\n');
      edited[1] = 'two changed';
      edited[17] = 'eighteen changed';
      return b.commit('b', { files: { 'src/app.ts': edited.join('\n') } });
    });
    const oid = s.repo.oid('b') as never;
    await roundTrip(
      s,
      () =>
        s.services.staging.revertHunkFromCommit(s.session, oid, sel('src/app.ts', [{ index: 0 }])),
      {
        afterRun: async () => {
          const now = await read(s, 'src/app.ts');
          expect(now).toContain('line 2\n');
          expect(now).toContain('eighteen changed');
        },
      },
    );
    expectOk(await s.undo());
    await roundTrip(s, () =>
      s.services.staging.revertHunkFromCommit(s.session, oid, sel('src/app.ts', [{ index: 1 }]), {
        toIndex: true,
      }),
    );
  });
});

describe.skipIf(!isOs('win32'))('Windows paths', () => {
  it('accepts backslash and drive-letter paths and restores CRLF files exactly', async () => {
    const s = await open();
    await write(s, 'docs/with space.md', 'changed\r\n');
    await roundTrip(s, () =>
      s.services.staging.stage(s.session, ['docs\\with space.md', s.abs('ünïcødé\\файл.txt')]),
    );
    await roundTrip(
      s,
      () => s.services.staging.discard(s.session, [s.abs('docs\\with space.md')]),
      {
        afterUndo: async () => {
          expect(await read(s, 'docs/with space.md')).toBe('changed\r\n');
        },
      },
    );
  });
});
