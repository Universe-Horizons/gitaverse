/** The generated bridge script and `shQuote` under a real POSIX shell. */
import { execFileSync } from 'node:child_process';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { unsafeRepoId, unsafeRepoPath, type Oid, type RepositoryInfo } from '@git-averse/domain';
import { isOs } from '@git-averse/git-fixtures';
import { RecordingLogger } from '@git-averse/testing';

import { RealFileSystem } from '../write/__fixtures__/real-os.js';

import { SequenceEditorBridge, shQuote } from './bridge.js';

let root: string;
let repo: RepositoryInfo;
const bridge = new SequenceEditorBridge({
  fs: new RealFileSystem(),
  platform: 'linux',
  logger: new RecordingLogger(),
});
const A = 'a'.repeat(40) as Oid;
const B = 'b'.repeat(40) as Oid;

beforeAll(async () => {
  root = await mkdtemp(join(tmpdir(), "git-averse bridge it's-"));
  await mkdir(join(root, '.git', 'rebase-merge'), { recursive: true });
  repo = {
    id: unsafeRepoId('bridge'),
    worktree: unsafeRepoPath(root),
    gitDir: unsafeRepoPath(join(root, '.git')),
    commonDir: unsafeRepoPath(join(root, '.git')),
    isBare: false,
    isShallow: false,
    objectFormat: 'sha1',
  };
});

afterAll(async () => {
  await rm(root, { recursive: true, force: true });
});

function runEditor(value: string, file: string): void {
  // git runs editors as: sh -c '<editor> "$@"' '<editor>' <file>
  execFileSync('/bin/sh', ['-c', `${value} "$@"`, value, file], { env: { PATH: '/usr/bin:/bin' } });
}

describe.skipIf(isOs('win32'))('bridge script under sh', () => {
  it('seq mode replaces the todo git proposes', async () => {
    const session = await bridge.prepare(
      repo,
      { text: `pick ${A}\nbreak\n`, messages: new Map([[B, 'msg for b\n']]) },
      undefined,
    );
    if (!session.ok) throw new Error('prepare');
    const todoFile = join(root, '.git', 'rebase-merge', 'git-rebase-todo');
    await writeFile(todoFile, 'pick 123 proposed by git\n# help\n');
    runEditor(session.value.env['GIT_SEQUENCE_EDITOR'] ?? '', todoFile);
    expect(await readFile(todoFile, 'utf8')).toBe(`pick ${A}\nbreak\n`);
  });

  it.each([
    [`pick ${A} a\nreword ${B} b\n`, 'msg for b\n'],
    [`pick ${A} a\nfixup -c ${B} b\n`, 'msg for b\n'],
    [`pick ${B} b\nexec make\n`, 'msg for b\n'],
    [`pick ${B} b\npick ${A} a\n`, 'original\n'],
    [`reword ${B}\nlabel x\nmerge -C ${A} x\n`, 'original\n'],
    ['merge x\n', 'original\n'],
    ['', 'original\n'],
  ])('msg mode after done %j gives %j', async (done, expected) => {
    const session = await bridge.prepare(
      repo,
      { text: 'break\n', messages: new Map([[B, 'msg for b\n']]) },
      undefined,
    );
    if (!session.ok) throw new Error('prepare');
    await writeFile(join(root, '.git', 'rebase-merge', 'done'), done);
    const msgFile = join(root, '.git', 'COMMIT_EDITMSG');
    await writeFile(msgFile, 'original\n');
    runEditor(session.value.env['GIT_EDITOR'] ?? '', msgFile);
    expect(await readFile(msgFile, 'utf8')).toBe(expected);
  });

  it('msg mode without a done file leaves the message alone', async () => {
    const session = await bridge.prepare(repo, { text: 'break\n', messages: new Map() }, undefined);
    if (!session.ok) throw new Error('prepare');
    await rm(join(root, '.git', 'rebase-merge', 'done'), { force: true });
    const msgFile = join(root, '.git', 'MERGE_MSG');
    await writeFile(msgFile, 'keep\n');
    runEditor(session.value.env['GIT_EDITOR'] ?? '', msgFile);
    expect(await readFile(msgFile, 'utf8')).toBe('keep\n');
  });

  it('shQuote survives any string under sh (property)', () => {
    fc.assert(
      fc.property(
        fc.string({ unit: 'binary', maxLength: 40 }).filter((s) => !s.includes('\0')),
        (s) => {
          const out = execFileSync('/bin/sh', ['-c', `printf '%s' ${shQuote(s)}`], {
            encoding: 'utf8',
          });
          expect(out).toBe(s);
        },
      ),
      { numRuns: 60 },
    );
  });
});
