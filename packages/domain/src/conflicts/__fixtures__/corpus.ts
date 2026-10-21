/**
 * Conflicted files produced by real git (test code only): every case builds a repository in an
 * isolated git-fixtures environment, stops an operation on a conflict and captures the file as
 * git wrote it, plus two oracles computed by git itself from the index stages:
 * `git merge-file -p --ours` and `--theirs` (the merge result with every conflict resolved to
 * one side, non-conflicting changes merged), with the same marker size.
 *
 * Used by the golden test (recording) and by the integration test (live, against the git under
 * test).
 */
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import {
  RepoFixture,
  type IsolatedGitEnv,
  type Repo,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';

import type { ConflictStyle } from '../types.js';

export interface CorpusCase {
  readonly name: string;
  /** Style configured in git (`merge.conflictStyle`) and given to the parser. */
  readonly style: ConflictStyle;
  /** Path of the conflicted file. */
  readonly path: string;
  readonly markerSize?: number;
  /** Paths to give `sideLabels` (rename cases). */
  readonly paths?: readonly string[];
  readonly recipe: (b: RepoFixtureBuilder) => RepoFixtureBuilder;
  /** Runs the conflicting operation (must leave `path` conflicted). */
  readonly trigger: (repo: Repo) => Promise<void>;
}

export interface CapturedCase {
  readonly conflicted: Uint8Array;
  readonly favorOurs: Uint8Array;
  readonly favorTheirs: Uint8Array;
}

const lines = (...xs: readonly string[]): string => xs.map((x) => `${x}\n`).join('');
const range = (from: number, to: number): string[] =>
  Array.from({ length: to - from + 1 }, (_, i) => `line ${String(from + i)}`);

async function conflictingGit(repo: Repo, args: readonly string[]): Promise<void> {
  const r = await repo.git(args, { expectFail: true });
  if (r.code === 0) throw new Error(`expected a conflict from git ${args.join(' ')}`);
}

const mergeTheirs = (repo: Repo): Promise<void> =>
  conflictingGit(repo, ['merge', '--no-edit', 'theirs']);

/** Two branches editing the same file; `main` holds ours, `theirs` holds theirs. */
function twoSided(
  path: string,
  base: string,
  ours: string,
  theirs: string,
  extra: Readonly<Record<string, string>> = {},
): (b: RepoFixtureBuilder) => RepoFixtureBuilder {
  return (b) =>
    b
      .commit('c-base', { files: { ...extra, [path]: base } })
      .branch('theirs', { checkout: true })
      .commit('c-theirs', { files: { [path]: theirs } })
      .checkout('main')
      .commit('c-ours', { files: { [path]: ours } });
}

const base10 = lines(...range(1, 10));
const many = lines(...range(1, 40));
const manyOurs = lines(
  ...range(1, 4),
  'ours 5',
  ...range(6, 14),
  'ours 15',
  'ours 15b',
  ...range(16, 30),
  ...range(32, 40),
);
const manyTheirs = lines(
  'theirs 1',
  ...range(2, 4),
  'theirs 5',
  ...range(6, 14),
  ...range(16, 29),
  'theirs 30',
  'line 31',
  ...range(32, 39),
  'theirs 40',
);
const tenOurs = lines(...range(1, 4), 'X', 'ours a', 'ours b', ...range(8, 10));
const tenTheirs = lines(...range(1, 4), 'X', 'theirs a', ...range(8, 10));

const styles: readonly ConflictStyle[] = ['merge', 'diff3', 'zdiff3'];

/** The same content conflict in every style. */
const perStyle: CorpusCase[] = styles.flatMap((style): CorpusCase[] => [
  {
    name: `${style}-basic`,
    style,
    path: 'file.txt',
    recipe: (b) =>
      twoSided('file.txt', base10, tenOurs, tenTheirs)(b.config('merge.conflictStyle', style)),
    trigger: mergeTheirs,
  },
  {
    name: `${style}-multi`,
    style,
    path: 'notes.md',
    recipe: (b) =>
      twoSided('notes.md', many, manyOurs, manyTheirs)(b.config('merge.conflictStyle', style)),
    trigger: mergeTheirs,
  },
  {
    name: `${style}-crlf`,
    style,
    path: 'win.txt',
    recipe: (b) =>
      twoSided(
        'win.txt',
        'a\r\nb\r\nc\r\nd\r\n',
        'a\r\nB ours\r\nc\r\nd\r\n',
        'a\r\nB theirs\r\nC theirs\r\nd\r\n',
      )(b.config('merge.conflictStyle', style)),
    trigger: mergeTheirs,
  },
  {
    name: `${style}-no-final-newline`,
    style,
    path: 'tail.txt',
    recipe: (b) =>
      twoSided(
        'tail.txt',
        'a\nb\nend',
        'a\nb\nend ours',
        'a\nb\nend theirs',
      )(b.config('merge.conflictStyle', style)),
    trigger: mergeTheirs,
  },
]);

const special: CorpusCase[] = [
  {
    name: 'diff3-unicode',
    style: 'diff3',
    path: 'ünï/日本.txt',
    recipe: (b) =>
      b
        .config('merge.conflictStyle', 'diff3')
        .commit('c-base', { files: { 'ünï/日本.txt': lines('α', 'β 🙂', 'γ') } })
        .branch('feature/ünï', { checkout: true })
        .commit('c-theirs', { files: { 'ünï/日本.txt': lines('α', 'β 🎉 theirs', 'γ') } })
        .checkout('main')
        .commit('c-ours', { files: { 'ünï/日本.txt': lines('α', 'β 🙂 ours', 'γ') } }),
    trigger: (repo) => conflictingGit(repo, ['merge', '--no-edit', 'feature/ünï']),
  },
  {
    name: 'diff3-delete-vs-modify-lines',
    style: 'diff3',
    path: 'file.txt',
    recipe: (b) =>
      twoSided(
        'file.txt',
        base10,
        lines('line 1', 'line 2', ...range(7, 10)),
        tenTheirs,
      )(b.config('merge.conflictStyle', 'diff3')),
    trigger: mergeTheirs,
  },
  {
    name: 'merge-marker-size-11',
    style: 'merge',
    path: 'big.txt',
    markerSize: 11,
    recipe: (b) =>
      twoSided('big.txt', base10, tenOurs, tenTheirs, {
        '.gitattributes': 'big.txt conflict-marker-size=11\n',
      })(b),
    trigger: mergeTheirs,
  },
  {
    // Content that looks like markers: other lengths, other trailing characters, stray `=`.
    name: 'merge-marker-lookalikes',
    style: 'merge',
    path: 'doc.rst',
    recipe: (b) =>
      twoSided(
        'doc.rst',
        lines('Title', '=======', '', '<<<<<<<<< nine', 'body', '>>>>>>>x'),
        lines('Title', '=======', '', '<<<<<<<<< nine', 'body ours', '|||||||', '>>>>>>>x'),
        lines(
          'Title',
          '=======',
          '',
          '<<<<<<<<< nine',
          'body theirs',
          '======== eight',
          '>>>>>>>x',
        ),
      )(b),
    trigger: mergeTheirs,
  },
  {
    // Criss-cross history: the virtual merge base is itself conflicted, so the diff3 base
    // section holds nested markers of size 9.
    name: 'diff3-criss-cross',
    style: 'diff3',
    path: 'f.txt',
    recipe: (b) =>
      b
        .config('merge.conflictStyle', 'diff3')
        .commit('c-base', { files: { 'f.txt': lines('1', '2', '3') } })
        .branch('side-b')
        .commit('c-a', { files: { 'f.txt': lines('1', 'A', '3') } })
        .branch('tip-a0')
        .checkout('side-b')
        .commit('c-b', { files: { 'f.txt': lines('1', 'B', '3') } })
        .branch('side-b1')
        .checkout('main')
        .exec(['merge', '-q', '-s', 'ours', '--no-edit', 'side-b'])
        .commit('c-m1', { files: { 'f.txt': lines('1', 'AB', '3') } })
        .checkout('side-b1')
        .exec(['merge', '-q', '-s', 'ours', '--no-edit', 'tip-a0'])
        .commit('c-m2', { files: { 'f.txt': lines('1', 'BA', '3') } }),
    trigger: (repo) => conflictingGit(repo, ['merge', '--no-edit', 'main']),
  },
  {
    // Rename on one side: labels carry `:<path>` suffixes.
    name: 'diff3-rename-labels',
    style: 'diff3',
    path: 'b.txt',
    paths: ['a.txt', 'b.txt'],
    recipe: (b) =>
      b
        .config('merge.conflictStyle', 'diff3')
        .commit('c-base', { files: { 'a.txt': lines(...range(1, 20)) } })
        .branch('theirs', { checkout: true })
        .commit('c-theirs', {
          files: { 'b.txt': lines(...range(1, 9), 'theirs 10', ...range(11, 20)) },
          remove: ['a.txt'],
        })
        .checkout('main')
        .commit('c-ours', {
          files: { 'a.txt': lines(...range(1, 9), 'ours 10', ...range(11, 20)) },
        }),
    trigger: mergeTheirs,
  },
  {
    // Rebase: theirs is `<abbrev> (<subject>)`, the base is `parent of ...`.
    name: 'diff3-rebase-labels',
    style: 'diff3',
    path: 'file.txt',
    recipe: (b) =>
      twoSided(
        'file.txt',
        base10,
        tenOurs,
        tenTheirs,
      )(b.config('merge.conflictStyle', 'diff3')).checkout('theirs'),
    trigger: (repo) => conflictingGit(repo, ['rebase', 'main']),
  },
  {
    name: 'merge-cherry-pick-labels',
    style: 'merge',
    path: 'file.txt',
    recipe: (b) => twoSided('file.txt', base10, tenOurs, tenTheirs)(b),
    trigger: (repo) => conflictingGit(repo, ['cherry-pick', 'theirs']),
  },
  {
    name: 'merge-stash-labels',
    style: 'merge',
    path: 'file.txt',
    recipe: (b) =>
      b
        .commit('c-base', { files: { 'file.txt': base10 } })
        .files({ 'file.txt': tenTheirs })
        .exec(['stash', 'push', '-q'])
        .commit('c-ours', { files: { 'file.txt': tenOurs } }),
    trigger: (repo) => conflictingGit(repo, ['stash', 'apply']),
  },
  {
    // Both sides add the same path: no stage 1, the base is empty.
    name: 'diff3-add-add',
    style: 'diff3',
    path: 'new.txt',
    recipe: (b) =>
      b
        .config('merge.conflictStyle', 'diff3')
        .commit('c-base', { files: { 'keep.txt': 'k\n' } })
        .branch('theirs', { checkout: true })
        .commit('c-theirs', { files: { 'new.txt': lines('shared', 'theirs') } })
        .checkout('main')
        .commit('c-ours', { files: { 'new.txt': lines('shared', 'ours') } }),
    trigger: mergeTheirs,
  },
];

/** Every corpus case. */
export const corpus: readonly CorpusCase[] = [...perStyle, ...special];

async function stageBlob(repo: Repo, stage: 1 | 2 | 3, path: string): Promise<Uint8Array> {
  const r = await repo.git(['cat-file', 'blob', `:${String(stage)}:${path}`], {
    expectFail: true,
  });
  return r.code === 0 ? r.stdout : new Uint8Array();
}

/** Builds the case in `env`, runs its trigger and captures the conflicted file and oracles. */
export async function captureCase(env: IsolatedGitEnv, c: CorpusCase): Promise<CapturedCase> {
  const repo = await c.recipe(RepoFixture.in(env, { name: c.name })).build();
  const tmp = await mkdtemp(join(repo.path, '..', `${c.name}-stages-`));
  try {
    await c.trigger(repo);
    const conflicted = new Uint8Array(await readFile(join(repo.path, c.path)));
    const [base, ours, theirs] = await Promise.all([
      stageBlob(repo, 1, c.path),
      stageBlob(repo, 2, c.path),
      stageBlob(repo, 3, c.path),
    ]);
    const files = { base: join(tmp, 'base'), ours: join(tmp, 'ours'), theirs: join(tmp, 'theirs') };
    await writeFile(files.base, base);
    await writeFile(files.ours, ours);
    await writeFile(files.theirs, theirs);
    const favor = async (side: '--ours' | '--theirs'): Promise<Uint8Array> => {
      const r = await repo.git(
        [
          'merge-file',
          '-p',
          side,
          `--marker-size=${String(c.markerSize ?? 7)}`,
          files.ours,
          files.base,
          files.theirs,
        ],
        { expectFail: true },
      );
      if (r.code < 0) throw new Error(`git merge-file failed: ${r.stderr}`);
      return r.stdout;
    };
    return { conflicted, favorOurs: await favor('--ours'), favorTheirs: await favor('--theirs') };
  } finally {
    await rm(tmp, { recursive: true, force: true });
    await repo.dispose();
  }
}
