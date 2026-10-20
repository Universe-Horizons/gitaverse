import type { RepoFixtureBuilder } from './builder.js';

/** Every scenario of the catalogue. */
export const scenarioNames = [
  'basic',
  'tracked-branch',
  'detached',
  'bare',
  'shallow',
  'worktrees',
  'submodules',
  'sha256',
  'unicode-paths',
  'crlf',
  'conflict',
  'octopus',
  'orphan',
  'large-tags',
  'hooks-reject',
  'index-locked',
  'dirty-tree',
  'binary',
  'renames',
  'empty',
] as const;

export type ScenarioName = (typeof scenarioNames)[number];

type Recipe = (b: RepoFixtureBuilder) => RepoFixtureBuilder;

const history = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('a', { files: { 'README.md': 'hello\n', 'src/index.ts': 'export {};\n' } })
    .commit('b', { files: { 'README.md': 'hello world\n' } })
    .commit('c', { files: { 'docs/guide.md': '# Guide\n' } });

const pngLike = new Uint8Array([
  0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0xff, 0xfe,
]);

/** Scenario recipes: each takes a fresh builder and returns it with the scenario's steps added. */
export const scenarios: Record<ScenarioName, Recipe> = {
  basic: (b) => history(b).branch('feature', { at: 'b' }),

  'tracked-branch': (b) =>
    b
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .commit('b', { files: { 'README.md': 'hello world\n' } })
      .remote('origin')
      .commit('c', { files: { 'local.txt': 'only local\n' } })
      .branch('feature', { at: 'b' }),

  detached: (b) => history(b).detach('b'),

  bare: (b) =>
    history(b.init({ bare: true }))
      .branch('feature', { at: 'b' })
      .tag('v1.0.0', { at: 'b', message: 'release' }),

  shallow: (b) => {
    let x = b;
    for (let i = 1; i <= 5; i++)
      x = x.commit(`s${String(i)}`, { files: { 'f.txt': `rev ${String(i)}\n` } });
    return x.shallow(2);
  },

  worktrees: (b) =>
    history(b)
      .branch('feature', { at: 'b' })
      .worktree('wt-1', { branch: 'feature' })
      .worktree('wt-detached', { detach: true }),

  submodules: (b) =>
    b.commit('a', { files: { 'README.md': 'super\n' } }).submodule('lib', {
      from: b.sibling().commit('lib-a', { files: { 'lib.txt': 'library\n' } }),
      path: 'vendor/lib',
    }),

  sha256: (b) =>
    b
      .init({ objectFormat: 'sha256' })
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .commit('b', { files: { 'README.md': 'hello world\n' } }),

  // Every name is valid on Windows too (no `"`, `*`, `?`, `:`, `<`, `>`, `|` or control
  // characters), so the catalogue builds on the whole OS matrix; non-ASCII names already force
  // git's C-quoting, and `[`/`]` exercise literal pathspecs.
  'unicode-paths': (b) =>
    b
      .commit('a', {
        files: {
          'café.txt': 'accent\n',
          '日本語/ファイル.md': 'japanese\n',
          'with space/file name.txt': 'spaces\n',
          'emoji-😀.txt': 'emoji\n',
          "apostrophe'and#hash.txt": 'punctuation\n',
          '[glob]{set}.txt': 'glob characters\n',
        },
      })
      .commit('b', { files: { 'café.txt': 'accent changed\n' } }),

  crlf: (b) =>
    b
      .crlf('windows.txt', 'one\ntwo\nthree\n')
      .files({ 'unix.txt': 'one\ntwo\nthree\n', 'mixed.txt': 'one\r\ntwo\nthree\r\n' })
      .exec(['add', '--', 'windows.txt', 'unix.txt', 'mixed.txt'])
      .commit('a'),

  conflict: (b) => b.commit('a', { files: { 'README.md': 'hello\n' } }).conflict(),

  octopus: (b) =>
    b
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .branch('b1', { checkout: true })
      .commit('b1', { files: { 'one.txt': '1\n' } })
      .checkout('main')
      .branch('b2', { checkout: true })
      .commit('b2', { files: { 'two.txt': '2\n' } })
      .checkout('main')
      .branch('b3', { checkout: true })
      .commit('b3', { files: { 'three.txt': '3\n' } })
      .checkout('main')
      .commit('m', { files: { 'main.txt': 'm\n' } })
      .merge(['b1', 'b2', 'b3'], { label: 'octopus' }),

  orphan: (b) =>
    b
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .orphan('orphan-branch')
      .commit('o1', { files: { 'ORPHAN.md': 'no parent\n' } }),

  'large-tags': (b) => {
    let x = history(b);
    for (let i = 0; i < 120; i++) {
      const name = `v0.${String(i)}.0`;
      x = i % 2 === 0 ? x.tag(name) : x.tag(name, { message: `release ${name}` });
    }
    return x;
  },

  'hooks-reject': (b) =>
    b
      .commit('a', { files: { 'README.md': 'hello\n' } })
      .hook('pre-commit', 'echo "rejected by hook" >&2', { exit: 1 })
      .hook('commit-msg', 'echo "message rejected" >&2', { exit: 1 })
      .hook('pre-push', 'echo "push rejected" >&2', { exit: 1 }),

  'index-locked': (b) => b.commit('a', { files: { 'README.md': 'hello\n' } }).lock(),

  'dirty-tree': (b) =>
    b
      .commit('a', {
        files: {
          'tracked.txt': 'one\n',
          'staged.txt': 'one\n',
          'deleted.txt': 'one\n',
          'gone.txt': 'one\n',
        },
      })
      .files({ 'tracked.txt': 'one\nunstaged change\n', 'staged.txt': 'one\nstaged change\n' })
      .exec(['add', '--', 'staged.txt'])
      .files({ 'added.txt': 'new and staged\n' })
      .exec(['add', '--', 'added.txt'])
      .files({ 'untracked.txt': 'untracked\n' })
      .exec(['rm', '-q', '--', 'gone.txt'])
      .files({ 'ignored.log': 'ignored\n', '.gitignore': '*.log\n' })
      .deleteFiles('deleted.txt'),

  binary: (b) =>
    b
      .commit('a', { files: { 'image.png': pngLike, 'text.txt': 'text\n' } })
      .commit('b', { files: { 'image.png': new Uint8Array([...pngLike, 0, 1, 2, 3]) } }),

  renames: (b) =>
    b
      .commit('a', {
        files: {
          'old-name.txt':
            'a fairly long line of text that makes similarity detection reliable\n'.repeat(10),
          'dir/one.txt':
            'first file of a directory that is going to be renamed as a whole\n'.repeat(10),
          'dir/two.txt':
            'second file of a directory that is going to be renamed as a whole\n'.repeat(10),
        },
      })
      .exec(['mv', 'old-name.txt', 'new-name.txt'])
      .commit('b', { message: 'rename file' })
      .exec(['mv', 'dir', 'renamed-dir'])
      .commit('c', { message: 'rename directory' }),

  empty: (b) => b,
};
