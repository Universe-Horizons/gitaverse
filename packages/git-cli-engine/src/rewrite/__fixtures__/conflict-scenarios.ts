/**
 * Repositories whose `main` (ours) and `theirs` branches conflict in one specific way when
 * merged, cherry-picked or rebased. Shared by the integration tests and the golden recorders.
 *
 * Every recipe leaves `main` checked out, with labels `base`, `ours` and `theirs`.
 */
import type { RepoFixtureBuilder } from '@git-averse/git-fixtures';

/** The conflict types the engine must handle (implementation-plan.md M-29). */
export const conflictScenarioNames = [
  'content',
  'add-add',
  'delete-modify',
  'modify-delete',
  'rename-rename',
  'rename-delete',
  'binary',
  'submodule',
  'unicode-path',
] as const;
export type ConflictScenarioName = (typeof conflictScenarioNames)[number];

const gitlinkA = '1'.repeat(40);
const gitlinkB = '2'.repeat(40);
const gitlinkC = '3'.repeat(40);

function binary(seed: number): Uint8Array {
  const out = new Uint8Array(64);
  for (let i = 0; i < out.length; i++) out[i] = (i * 31 + seed) % 256;
  out[3] = 0; // a NUL byte makes git treat it as binary
  return out;
}

function gitlinkCommit(
  oid: string,
  message: string,
): (b: RepoFixtureBuilder) => RepoFixtureBuilder {
  return (b) =>
    b
      .exec(['update-index', '--add', '--cacheinfo', `160000,${oid},sub`])
      .exec(['commit', '-q', '-m', message]);
}

/** Base commit, `theirs` branch, ours change on `main`, theirs change on `theirs`. */
function diverge(
  b: RepoFixtureBuilder,
  base: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
  ours: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
  theirs: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
): RepoFixtureBuilder {
  const withBase = base(b.commit('root', { files: { 'README.md': 'readme\n' } }));
  const branched = ours(withBase.branch('theirs'));
  return theirs(branched.checkout('theirs')).checkout('main');
}

const text = 'line 1\nline 2\nline 3\nline 4\nline 5\n';

export const conflictScenarios: Readonly<
  Record<ConflictScenarioName, (b: RepoFixtureBuilder) => RepoFixtureBuilder>
> = {
  content: (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'f.txt': text } }),
      (x) => x.commit('ours', { files: { 'f.txt': text.replace('line 3', 'ours 3') } }),
      (x) => x.commit('theirs', { files: { 'f.txt': text.replace('line 3', 'theirs 3') } }),
    ),
  'add-add': (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'other.txt': 'o\n' } }),
      (x) => x.commit('ours', { files: { 'new.txt': 'ours\n' } }),
      (x) => x.commit('theirs', { files: { 'new.txt': 'theirs\n' } }),
    ),
  'delete-modify': (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'f.txt': text } }),
      (x) => x.commit('ours', { remove: ['f.txt'] }),
      (x) => x.commit('theirs', { files: { 'f.txt': `${text}theirs\n` } }),
    ),
  'modify-delete': (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'f.txt': text } }),
      (x) => x.commit('ours', { files: { 'f.txt': `${text}ours\n` } }),
      (x) => x.commit('theirs', { remove: ['f.txt'] }),
    ),
  'rename-rename': (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'f.txt': text } }),
      (x) => x.commit('ours', { files: { 'ours.txt': text }, remove: ['f.txt'] }),
      (x) => x.commit('theirs', { files: { 'theirs.txt': text }, remove: ['f.txt'] }),
    ),
  'rename-delete': (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'f.txt': text } }),
      (x) => x.commit('ours', { files: { 'moved.txt': text }, remove: ['f.txt'] }),
      (x) => x.commit('theirs', { remove: ['f.txt'] }),
    ),
  binary: (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'img.bin': binary(1) } }),
      (x) => x.commit('ours', { files: { 'img.bin': binary(2) } }),
      (x) => x.commit('theirs', { files: { 'img.bin': binary(3) } }),
    ),
  submodule: (b) => {
    const withRoot = b.commit('root', { files: { 'README.md': 'readme\n' } });
    const base = gitlinkCommit(gitlinkA, 'base')(withRoot).branch('theirs');
    const ours = gitlinkCommit(gitlinkB, 'ours')(base).checkout('theirs');
    return gitlinkCommit(gitlinkC, 'theirs')(ours).checkout('main');
  },
  'unicode-path': (b) =>
    diverge(
      b,
      (x) => x.commit('base', { files: { 'dír/ñame with space.txt': text } }),
      (x) =>
        x.commit('ours', {
          files: { 'dír/ñame with space.txt': text.replace('line 2', 'ours ✓') },
        }),
      (x) =>
        x.commit('theirs', {
          files: { 'dír/ñame with space.txt': text.replace('line 2', 'theirs ✗') },
        }),
    ),
};

/** The gitlink commits of the `submodule` scenario (base, ours, theirs). */
export const submoduleGitlinks = { base: gitlinkA, ours: gitlinkB, theirs: gitlinkC } as const;
