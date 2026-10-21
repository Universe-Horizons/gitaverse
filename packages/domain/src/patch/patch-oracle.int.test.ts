import * as fc from 'fast-check';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import {
  RepoFixture,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import type { FileDiff, HunkSelection } from '../index.js';

import { arbSelection, changeIndices } from './__fixtures__/arb.js';
import {
  applyPatch,
  contentOf,
  emptyContent,
  expectedAfter,
  textOf,
  type Content,
} from './__fixtures__/content.js';
import { fileDiffsFromGit } from './__fixtures__/from-git.js';
import { PatchAlgebra } from './patch-algebra.js';
import type { PatchMode } from './types.js';

/*
 * Oracle: real `git apply`, run through git-fixtures (isolated environment, never the user's
 * configuration). For random selections over real `git diff` output (multi-hunk text, CRLF,
 * unicode paths with spaces, files without a final newline, newline added/removed, new,
 * deleted, renamed and mode-changed files), every generated patch must pass `git apply --check`
 * with the flags of its mode, apply, and leave exactly the content the selection describes
 * (computed independently by the test model, without patch text).
 */

const utf8 = new TextDecoder('utf-8', { fatal: true });
const RUNS = 40;
/** Each run spawns about eight git processes; slow runners (Windows) need more than 30 s. */
const ORACLE_TIMEOUT_MS = 180_000;

const lines = (prefix: string, n: number, eol = '\n'): string =>
  Array.from({ length: n }, (_, i) => `${prefix} ${String(i + 1)}${eol}`).join('');

const UNICODE = 'dir with space/ünïcödé 日本.txt';
const RENAMED_FROM = 'old name.txt';
const RENAMED_TO = 'moved dir/new name.txt';

/** HEAD content. */
const base: Readonly<Record<string, string>> = {
  'plain.txt': lines('line', 40),
  'crlf.txt': lines('row', 12, '\r\n'),
  [UNICODE]: 'α\nβ\nγ\nδ\nε\n',
  'no-newline.txt': 'a\nb\nc\nd',
  'add-newline.txt': 'p\nq',
  'drop-newline.txt': 'p\nq\n',
  'gone.txt': 'x\ny\nz\n',
  'run.sh': '#!/bin/sh\necho one\nexit 0\n',
  [RENAMED_FROM]: lines('stable rename content', 12),
};

function edit(text: string, f: (ls: string[]) => string[]): string {
  const nl = text.endsWith('\n');
  const ls = text.split('\n');
  if (nl) ls.pop();
  return f(ls).join('\n') + (nl ? '\n' : '');
}

/** Worktree content after the user's edits; null means deleted. */
const modified: Readonly<Record<string, string | null>> = {
  'plain.txt': edit(base['plain.txt'] ?? '', (ls) => {
    const out = [...ls];
    out.splice(1, 2, 'changed 2', 'changed 3', 'inserted');
    out.splice(19, 1);
    out.splice(30, 0, 'added a', 'added b');
    out.push('appended');
    return out;
  }),
  'crlf.txt':
    'row 1\r\nROW 2\r\nrow 3\r\nlf only\nrow 4\r\nrow 5\r\nrow 6\r\nrow 7\r\nrow 8\r\nrow 10\r\nrow 11\r\nrow 12\r\nrow 13\r\n',
  [UNICODE]: 'α\nΒ\nγ\nδ δ\nε\nζ\n',
  'no-newline.txt': 'a\nB\nc\nD',
  'add-newline.txt': 'p\nq\nr\n',
  'drop-newline.txt': 'p\nQ\nq',
  'gone.txt': null,
  'new file.txt': 'n1\nn2\nn3\nn4',
  'run.sh': '#!/bin/sh\nset -e\necho one\nexit 0\n',
  [RENAMED_FROM]: null,
  [RENAMED_TO]: edit(base[RENAMED_FROM] ?? '', (ls) => {
    const out = [...ls];
    out.splice(5, 1, 'edited after the move');
    return out;
  }),
};

let env: IsolatedGitEnv;

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});

afterAll(async () => {
  await env.dispose();
});

async function git(repo: Repo, args: readonly string[], stdin?: string): Promise<string> {
  const r = await repo.git(args, stdin === undefined ? {} : { stdin });
  return utf8.decode(r.stdout);
}

/**
 * Runs `git apply -v <args>` on `patch`. Fails when git rejects it, and also when git had to
 * look for a hunk elsewhere (`succeeded at N (offset K lines)`): generated hunk positions must
 * be exact, not merely close enough for git's search.
 */
async function check(repo: Repo, args: readonly string[], patch: string): Promise<void> {
  const r = await repo.git(['apply', '-v', ...args], { stdin: patch, expectFail: true });
  if (r.code !== 0 || /offset|fuzz/i.test(r.stderr)) {
    throw new Error(`git apply ${args.join(' ')} rejected the patch:\n${r.stderr}\n---\n${patch}`);
  }
}

async function writeWorktree(
  repo: Repo,
  files: Readonly<Record<string, string | null>>,
): Promise<void> {
  for (const [path, content] of Object.entries(files)) {
    if (content === null) await repo.deleteFile(path).catch(() => undefined);
    else await repo.writeFile(path, content);
  }
}

interface Entry {
  readonly mode: string;
  readonly content: Content;
}

async function indexEntry(repo: Repo, path: string): Promise<Entry | null> {
  const out = await git(repo, ['ls-files', '-s', '-z', '--', `:(literal)${path}`]);
  if (out === '') return null;
  const [mode = '', oid = ''] = (out.split('\t')[0] ?? '').split(' ');
  return { mode, content: contentOf(await git(repo, ['cat-file', 'blob', oid])) };
}

async function worktreeEntry(repo: Repo, path: string): Promise<Entry | null> {
  const r = await repo.git(['hash-object', '-w', '--no-filters', '--stdin-paths'], {
    stdin: `${path}\n`,
    expectFail: true,
  });
  if (r.code !== 0) return null;
  const oid = utf8.decode(r.stdout).trim();
  return { mode: '', content: contentOf(await git(repo, ['cat-file', 'blob', oid])) };
}

function isWhole(file: FileDiff, sel: HunkSelection): boolean {
  return file.hunks.every((h, i) => {
    const e = sel.hunks.find((x) => x.index === i);
    if (e === undefined) return changeIndices(h).length === 0;
    return e.lines === undefined || changeIndices(h).every((j) => e.lines?.includes(j) === true);
  });
}

function hasChange(file: FileDiff, sel: HunkSelection): boolean {
  return sel.hunks.some((e) => {
    const h = file.hunks[e.index];
    if (h === undefined) return false;
    const changes = changeIndices(h);
    return e.lines === undefined ? changes.length > 0 : e.lines.some((i) => changes.includes(i));
  });
}

/** Whether `file.path` exists after applying the selection. */
function presentAfter(file: FileDiff, whole: boolean, forward: boolean): boolean {
  if (!whole) return true;
  if (forward) return file.status !== 'D';
  return file.status !== 'A' && file.status !== 'R' && file.status !== 'C';
}

interface Scenario {
  readonly mode: PatchMode;
  /** Prepares the repository and returns the diff the hunks come from. */
  setup(repo: Repo): Promise<string>;
  /** Restores the prepared state after one run. */
  reset(repo: Repo): Promise<void>;
  /** `git apply` flags that must accept the patch, before applying. */
  readonly checks: readonly (readonly string[])[];
  /** Flags used to apply it. */
  readonly apply: readonly string[];
  /** Flags that must accept the patch afterwards (it is undoable). */
  readonly checksAfter: readonly (readonly string[])[];
  /** Where the real side lives. */
  readonly side: 'index' | 'worktree';
}

const diffArgs = ['diff', '--no-color', '--no-ext-diff', '--src-prefix=a/', '--dst-prefix=b/'];

async function baseRepo(): Promise<Repo> {
  return RepoFixture.in(env).commit('base', { files: base }).build();
}

const scenarios: readonly Scenario[] = [
  {
    mode: 'stage',
    side: 'index',
    async setup(repo) {
      await writeWorktree(repo, modified);
      await git(repo, ['add', '-N', '--', 'new file.txt', RENAMED_TO]);
      // Index 100755, worktree 100644: the index -> worktree diff carries a mode change.
      await git(repo, ['update-index', '--chmod=+x', '--', 'run.sh']);
      return git(repo, [...diffArgs, '-M']);
    },
    async reset(repo) {
      await git(repo, ['read-tree', 'HEAD']);
      await git(repo, ['add', '-N', '--', 'new file.txt', RENAMED_TO]);
      await git(repo, ['update-index', '--chmod=+x', '--', 'run.sh']);
    },
    checks: [['--check', '--cached']],
    apply: ['--cached'],
    checksAfter: [['--check', '--cached', '--reverse']],
  },
  {
    mode: 'unstage',
    side: 'index',
    async setup(repo) {
      await writeWorktree(repo, modified);
      await git(repo, ['add', '-A']);
      await git(repo, ['update-index', '--chmod=+x', '--', 'run.sh']);
      return git(repo, [...diffArgs, '--cached', '-M']);
    },
    async reset(repo) {
      await git(repo, ['reset', '-q']);
      await git(repo, ['add', '-A']);
      await git(repo, ['update-index', '--chmod=+x', '--', 'run.sh']);
    },
    checks: [['--check', '--cached', '--reverse']],
    apply: ['--cached', '--reverse'],
    checksAfter: [['--check', '--cached']],
  },
  {
    mode: 'discard',
    side: 'worktree',
    async setup(repo) {
      await writeWorktree(repo, modified);
      await git(repo, ['add', '-N', '--', 'new file.txt', RENAMED_TO]);
      return git(repo, [...diffArgs, '-M']);
    },
    async reset(repo) {
      await writeWorktree(repo, modified);
    },
    checks: [['--check', '--reverse']],
    apply: ['--reverse'],
    checksAfter: [['--check']],
  },
  {
    mode: 'revert',
    side: 'worktree',
    async setup(repo) {
      await writeWorktree(repo, modified);
      await git(repo, ['add', '-A']);
      await git(repo, ['update-index', '--chmod=+x', '--', 'run.sh']);
      await git(repo, ['commit', '-q', '-m', 'edits']);
      return git(repo, [...diffArgs, '-M', 'HEAD~1', 'HEAD']);
    },
    async reset(repo) {
      await git(repo, ['reset', '-q', '--hard', 'HEAD']);
      await git(repo, ['clean', '-fdq']);
    },
    checks: [
      ['--check', '--reverse'],
      ['--check', '--reverse', '--index'],
      ['--check', '--reverse', '--cached'],
    ],
    apply: ['--reverse'],
    checksAfter: [['--check']],
  },
];

describe.each(scenarios)('git apply oracle: $mode', (s) => {
  let repo: Repo;
  let files: FileDiff[];

  beforeAll(async () => {
    repo = await baseRepo();
    files = fileDiffsFromGit(await s.setup(repo));
  });

  async function read(path: string): Promise<Entry | null> {
    return s.side === 'index' ? indexEntry(repo, path) : worktreeEntry(repo, path);
  }

  it('the fixture diff covers every shape under test', () => {
    const byPath = new Map(files.map((f) => [f.path as string, f]));
    expect(byPath.get('plain.txt')?.hunks.length).toBeGreaterThanOrEqual(3);
    expect(byPath.get('crlf.txt')?.eol).toBe('mixed');
    expect(byPath.get(UNICODE)?.status).toBe('M');
    expect(byPath.get('no-newline.txt')?.noNewlineAtEof).toEqual({ old: true, new: true });
    expect(byPath.get('add-newline.txt')?.noNewlineAtEof).toEqual({ old: true, new: false });
    expect(byPath.get('drop-newline.txt')?.noNewlineAtEof).toEqual({ old: false, new: true });
    expect(byPath.get('gone.txt')?.status).toBe('D');
    expect(byPath.get('new file.txt')?.status).toBe('A');
    if (s.mode !== 'discard') {
      expect(byPath.get('run.sh')?.modeNew).not.toBe(byPath.get('run.sh')?.modeOld);
    }
    if (s.mode !== 'stage' && s.mode !== 'discard') {
      expect(byPath.get(RENAMED_TO)?.status).toBe('R');
    }
  });

  it(
    'accepts and applies every generated patch exactly',
    async () => {
      const forward = s.mode === 'stage';
      const arb = fc
        .nat({ max: files.length - 1 })
        .chain((i) => {
          const file = files[i];
          if (file === undefined) throw new Error('unreachable');
          return fc.tuple(fc.constant(file), arbSelection(file));
        })
        .filter(([file, sel]) => hasChange(file, sel));
      await fc.assert(
        fc.asyncProperty(arb, async ([file, sel]) => {
          try {
            const built = PatchAlgebra.build(file, sel, s.mode);
            if (!built.ok) throw new Error(`build failed: ${built.error.message.key}`);
            const patch = built.value;
            const whole = isWhole(file, sel);
            const realPath = forward ? (file.origPath ?? file.path) : file.path;
            const before = await read(realPath);
            for (const flags of s.checks) await check(repo, flags, patch);
            await check(repo, s.apply, patch);
            for (const flags of s.checksAfter) await check(repo, flags, patch);
            const after = await read(file.path);
            if (!presentAfter(file, whole, forward)) {
              expect(after).toBeNull();
              return;
            }
            expect(after).not.toBeNull();
            const expected = expectedAfter(file, before?.content ?? emptyContent, sel, forward);
            expect(textOf(after?.content ?? emptyContent)).toBe(textOf(expected));
            // The strict model applier (exact positions, exact markers) agrees with git.
            const strict = applyPatch(before?.content ?? emptyContent, patch, {
              reverse: !forward,
            });
            expect(textOf(strict)).toBe(textOf(expected));
            if (s.side === 'index' && file.modeOld !== undefined && file.modeNew !== undefined) {
              const target = forward ? file.modeNew : file.modeOld;
              if (file.status === 'M') expect(after?.mode).toBe(whole ? target : before?.mode);
            }
            // The reverse patch (plain `git apply`) undoes the change: the real side is restored.
            const undo = PatchAlgebra.reverse(patch);
            if (!undo.ok) throw new Error(`reverse failed: ${undo.error.message.key}`);
            // Applying `reverse(P)` with the flags that applied `P` restores the real side.
            await check(repo, ['--check', ...s.apply], undo.value);
            await check(repo, s.apply, undo.value);
            if (before !== null) {
              const restored = await read(realPath);
              expect(textOf(restored?.content ?? emptyContent)).toBe(textOf(before.content));
            }
          } finally {
            await s.reset(repo);
          }
        }),
        { numRuns: RUNS },
      );
    },
    ORACLE_TIMEOUT_MS,
  );

  it(
    'whole-file selections of every file apply',
    async () => {
      for (const file of files) {
        const sel: HunkSelection = {
          path: file.path,
          hunks: file.hunks.map((_, index) => ({ index })),
        };
        const built = PatchAlgebra.build(file, sel, s.mode);
        if (!built.ok) throw new Error(`${file.path}: ${built.error.message.key}`);
        try {
          for (const flags of s.checks) await check(repo, flags, built.value);
          await check(repo, s.apply, built.value);
        } finally {
          await s.reset(repo);
        }
      }
    },
    ORACLE_TIMEOUT_MS,
  );
});
