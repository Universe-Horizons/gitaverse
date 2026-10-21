/**
 * The golden corpus: every parser of this package, fed with output recorded from real git on
 * `git-fixtures` scenarios, using the exact commands (and FormatSpec formats) the engine runs.
 *
 * `golden.test.ts` verifies the recorded files on every run (and re-records them with
 * `GOLDEN_RECORD=1`); `golden.int.test.ts` re-runs the commands with the git under test and
 * diffs the parsed output against the folder of that git version.
 */
import { scenarios, type Repo, type RepoFixtureBuilder } from '@git-averse/git-fixtures';
import { ok, type Result } from '@git-averse/kernel';

import {
  CatFileBatchParser,
  CheckRefFormatParser,
  CommitRecordParser,
  ConfigListParser,
  DiffRawParser,
  FileHistoryParser,
  ForEachRefParser,
  FormatSpec,
  GraphRecordParser,
  LsFilesParser,
  LsTreeParser,
  RevParseParser,
  StashListParser,
  StatusV2Parser,
  SubmoduleStatusParser,
  UnifiedDiffParser,
  WorktreeListParser,
  parseGitVersion,
  type FormatCapabilities,
  type StreamingParser,
} from '../index.js';

import { feedChunks } from './bytes.js';
import { FIXTURE_ROOT, type GoldenInputs } from './golden-io.js';
import { batchRows } from './views.js';

/** Global options the engine's command builder always passes. */
const GLOBAL = ['-c', 'core.quotepath=false', '-c', 'color.ui=false', '-c', 'diff.renames=true'];

export interface RecordContext {
  /** Temporary root of the fixture environment (normalised to /FIXTURE in recorded files). */
  readonly root: string;
}

export interface GoldenCase {
  /** Parser directory under src (`log`, `refs`, ...). */
  readonly dir: string;
  /** File stem, unique within `dir`. */
  readonly name: string;
  readonly recipe: (b: RepoFixtureBuilder) => RepoFixtureBuilder;
  /** Runs git; `stdout` is the main input, other keys are extra inputs. */
  readonly record: (
    repo: Repo,
    caps: FormatCapabilities,
    ctx: RecordContext,
  ) => Promise<Record<string, Uint8Array>>;
  readonly parse: (inputs: GoldenInputs, caps: FormatCapabilities) => Result<unknown>;
  /** Streaming parsers: the same parse with the main input fed as `chunks`. */
  readonly parseChunks?: (
    chunks: readonly Uint8Array[],
    inputs: GoldenInputs,
    caps: FormatCapabilities,
  ) => Result<unknown>;
}

const enc = new TextEncoder();
const dec = new TextDecoder();

async function run(
  repo: Repo,
  args: readonly string[],
  o: { stdin?: string; cwd?: string; expectFail?: boolean } = {},
): Promise<Uint8Array> {
  return (await repo.git([...GLOBAL, ...args], o)).stdout;
}

function main(inputs: GoldenInputs): Uint8Array {
  const b = inputs['stdout'];
  if (b === undefined) throw new Error('golden case without a main input');
  return b;
}

/** Builds `parse`/`parseChunks` for a streaming parser. */
function streaming<T>(
  make: (caps: FormatCapabilities) => StreamingParser<T>,
  view: (records: readonly T[]) => unknown = (r) => r,
): Pick<GoldenCase, 'parse' | 'parseChunks'> {
  const parseChunks = (
    chunks: readonly Uint8Array[],
    _inputs: GoldenInputs,
    caps: FormatCapabilities,
  ): Result<unknown> => {
    const r = feedChunks(make(caps), chunks);
    return r.ok ? ok(view(r.value)) : r;
  };
  return {
    parseChunks,
    parse: (inputs, caps) => parseChunks([main(inputs)], inputs, caps),
  };
}

const graphCase = (
  name: string,
  recipe: GoldenCase['recipe'],
  args: readonly string[],
  oidLen: 20 | 32 = 20,
): GoldenCase => ({
  dir: 'log',
  name,
  recipe,
  record: async (repo, caps) => ({
    stdout: await run(repo, ['log', '-z', `--format=${FormatSpec.graph(caps).format}`, ...args]),
  }),
  // A small batch size makes every corpus file span several batches.
  ...streaming(() => new GraphRecordParser({ oidLen, batchSize: 2 }), batchRows),
});

const commitCase = (
  name: string,
  recipe: GoldenCase['recipe'],
  signatures: boolean,
  args: readonly string[] = ['--all', '--topo-order'],
): GoldenCase => ({
  dir: 'log',
  name,
  recipe,
  record: async (repo, caps) => ({
    stdout: await run(repo, [
      'log',
      '-z',
      `--format=${FormatSpec.commitFull(caps, { signatures }).format}`,
      ...args,
    ]),
  }),
  ...streaming(() => new CommitRecordParser({ signatures })),
});

const fileHistoryCase = (
  name: string,
  recipe: GoldenCase['recipe'],
  args: readonly string[],
): GoldenCase => ({
  dir: 'log',
  name,
  recipe,
  record: async (repo, caps) => ({
    stdout: await run(repo, [
      'log',
      '-z',
      '--name-status',
      `--format=${FormatSpec.fileHistory(caps).format}`,
      ...args,
    ]),
  }),
  ...streaming(() => new FileHistoryParser()),
});

const refsCase = (
  name: string,
  recipe: GoldenCase['recipe'],
  enrich: readonly ('annotation' | 'aheadBehindHead')[],
): GoldenCase => ({
  dir: 'refs',
  name,
  recipe,
  record: async (repo, caps) => ({
    stdout: await run(repo, [
      'for-each-ref',
      `--format=${FormatSpec.forEachRef(caps, { enrich }).format}`,
    ]),
  }),
  ...streaming((caps) => new ForEachRefParser(FormatSpec.forEachRef(caps, { enrich }).atoms)),
});

const STATUS_ARGS = [
  'status',
  '--porcelain=v2',
  '-z',
  '--branch',
  '--show-stash',
  '--untracked-files=all',
  '--ignored',
];

const statusCase = (name: string, recipe: GoldenCase['recipe']): GoldenCase => ({
  dir: 'status',
  name,
  recipe,
  record: async (repo) => ({ stdout: await run(repo, STATUS_ARGS) }),
  parse: (inputs) => new StatusV2Parser().parseAll(main(inputs), { untrackedMode: 'all' }),
});

const diffCases = (
  name: string,
  recipe: GoldenCase['recipe'],
  range: readonly string[] | ((repo: Repo) => readonly string[]),
): GoldenCase[] => {
  const revs = (repo: Repo): readonly string[] =>
    typeof range === 'function' ? range(repo) : range;
  return [
    {
      dir: 'diff',
      name: `raw-${name}`,
      recipe,
      record: async (repo) => ({
        stdout: await run(repo, ['diff', '--raw', '-z', '--numstat', '-M', ...revs(repo)]),
      }),
      parse: (inputs) => new DiffRawParser().parseAll(main(inputs)),
    },
    {
      dir: 'diff',
      name: `patch-${name}`,
      recipe,
      record: async (repo) => ({
        stdout: await run(repo, [
          'diff',
          '-p',
          '-M',
          '--no-ext-diff',
          '--src-prefix=a/',
          '--dst-prefix=b/',
          ...revs(repo),
        ]),
      }),
      ...streaming(() => new UnifiedDiffParser()),
    },
  ];
};

const revParseCase = (
  name: string,
  recipe: GoldenCase['recipe'],
  where: (repo: Repo, ctx: RecordContext) => string = (repo) => repo.path,
): GoldenCase => ({
  dir: 'repo',
  name: `rev-parse-${name}`,
  recipe,
  record: async (repo, _caps, ctx) => {
    const cwd = where(repo, ctx);
    return {
      stdout: await run(repo, RevParseParser.args, { cwd, expectFail: true }),
      symbolic: await run(repo, RevParseParser.symbolicRefArgs, { cwd, expectFail: true }),
      path: enc.encode(cwd),
    };
  },
  parse: (inputs) =>
    new RevParseParser().parseAll(
      main(inputs),
      dec.decode(inputs['path']),
      inputs['symbolic'] ?? new Uint8Array(0),
    ),
});

const unicodeChanges = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  scenarios['unicode-paths'](b)
    .files({ 'with space/file name.txt': 'spaces changed\n', 'nouveau é.txt': 'untracked\n' })
    .exec(['mv', '--', '日本語/ファイル.md', '日本語/名前 変更.md'])
    .exec(['add', '--', 'nouveau é.txt']);

const crlfChanges = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  scenarios
    .crlf(b)
    .crlf('windows.txt', 'one\ntwo changed\nthree\nfour\n')
    .files({ 'mixed.txt': 'one\r\ntwo\nthree changed\r\n' })
    .exec(['add', '--', 'windows.txt', 'mixed.txt'])
    .commit('b');

const noNewline = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('a', {
      files: { 'both.txt': 'one\ntwo', 'gain.txt': 'one\ntwo', 'lose.txt': 'one\ntwo\n' },
    })
    .commit('b', {
      files: { 'both.txt': 'one\nthree', 'gain.txt': 'one\ntwo\n', 'lose.txt': 'one\ntwo' },
    });

const modes = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('a', { files: { 'run.sh': 'echo hi\n', 'gone.txt': 'bye\n' } })
    .exec(['update-index', '--chmod=+x', '--', 'run.sh'])
    .commit('b', { remove: ['gone.txt'], files: { 'added.txt': 'new\n' } });

const messages = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('a', {
      files: { 'a.txt': 'a\n' },
      message:
        'Add the first file\n\nA body paragraph\nspanning two lines.\n\nSigned-off-by: Fixture User <fixture@example.com>\nCo-authored-by: Zoë Ünicode <zoe@example.com>\n',
    })
    .commit('b', {
      files: { 'b.txt': 'b\n' },
      message: 'Subject on\ntwo lines\n\nBody with\ttab and \u{1f600} emoji',
      author: { name: 'Zoë Ünicode', email: 'zoe@example.com' },
    })
    .commit('c', { files: { 'c.txt': 'c\n' }, message: 'Fix ✓ émoji 😀 in subject' });

const stashes = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  b
    .commit('a', { files: { 'README.md': 'hello\n' } })
    .stash({ message: 'first wip', files: { 'README.md': 'dirty one\n' } })
    .stash({
      message: 'with untracked é',
      files: { 'README.md': 'dirty two\n', 'new file.txt': 'untracked\n' },
      includeUntracked: true,
    });

const tagged = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  scenarios
    .basic(b)
    .tag('v1.0.0', { at: 'b', message: 'Release 1.0.0\n\nRelease notes\nwith two lines.' })
    .tag('lightweight', { at: 'a' })
    .tag('v2-one-line', { message: 'One line message' });

const stagedRename = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  scenarios
    .renames(b)
    .stash({ message: 'saved', files: { 'new-name.txt': 'stashed change\n' } })
    .exec(['mv', '--', 'new-name.txt', 'moved name.txt'])
    .files({ 'renamed-dir/one.txt': 'modified in worktree\n' });

const submoduleChanges = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  scenarios.submodules(b).files({
    'vendor/lib/lib.txt': 'changed inside the submodule\n',
    'vendor/lib/untracked.txt': 'untracked inside the submodule\n',
  });

const catFileStdin = 'HEAD\nHEAD^{tree}\nHEAD:README.md\nv1.0.0\nno-such-object\nHEAD:empty.txt\n';

const catFileRecipe = (b: RepoFixtureBuilder): RepoFixtureBuilder =>
  scenarios
    .basic(b)
    .commit('d', { files: { 'empty.txt': '' } })
    .tag('v1.0.0', { at: 'b', message: 'release' });

/** Every golden case. */
export const goldenCases: readonly GoldenCase[] = [
  // log: graph tier
  graphCase('graph-basic', scenarios.basic, ['--all', '--topo-order']),
  graphCase('graph-octopus', scenarios.octopus, ['--all', '--topo-order']),
  graphCase('graph-orphan', scenarios.orphan, ['--all', '--date-order']),
  graphCase('graph-messages', messages, ['HEAD']),
  graphCase('graph-sha256', scenarios.sha256, ['--all'], 32),
  graphCase('graph-first-parent', scenarios.octopus, ['--first-parent', 'HEAD']),
  // log: full commits
  commitCase('commit-basic', scenarios.basic, false),
  commitCase('commit-messages', messages, false),
  commitCase('commit-octopus-signatures', scenarios.octopus, true),
  commitCase('commit-orphan', scenarios.orphan, false),
  commitCase('commit-sha256', scenarios.sha256, false),
  commitCase('commit-show-one', scenarios.basic, true, ['--no-walk', 'HEAD']),
  // log: stash list
  {
    dir: 'log',
    name: 'stash-list',
    recipe: stashes,
    record: async (repo) => ({
      stdout: await run(repo, ['stash', 'list', '-z', `--format=${FormatSpec.stashList().format}`]),
    }),
    ...streaming(() => new StashListParser()),
  },
  {
    dir: 'log',
    name: 'stash-list-empty',
    recipe: scenarios.basic,
    record: async (repo) => ({
      stdout: await run(repo, ['stash', 'list', '-z', `--format=${FormatSpec.stashList().format}`]),
    }),
    ...streaming(() => new StashListParser()),
  },
  // log: file history
  fileHistoryCase('history-follow-rename', scenarios.renames, ['--follow', '--', 'new-name.txt']),
  fileHistoryCase('history-directory', scenarios.renames, ['--', 'renamed-dir', 'dir']),
  fileHistoryCase('history-unicode', scenarios['unicode-paths'], ['--', 'café.txt']),
  fileHistoryCase('history-merges', scenarios.octopus, ['--', 'one.txt', 'two.txt']),
  // refs
  refsCase('refs-tags-enriched', tagged, ['annotation', 'aheadBehindHead']),
  refsCase('refs-tracked', scenarios['tracked-branch'], []),
  refsCase('refs-worktrees', scenarios.worktrees, ['aheadBehindHead']),
  refsCase('refs-sha256', scenarios.sha256, ['annotation']),
  refsCase('refs-empty', scenarios.empty, ['annotation']),
  {
    dir: 'refs',
    name: 'check-ref-format',
    recipe: scenarios.empty,
    record: async (repo) => ({
      stdout: await run(repo, ['check-ref-format', '--normalize', 'refs/heads//feature/x']),
    }),
    parse: (inputs) => new CheckRefFormatParser().parseAll(main(inputs)),
  },
  // status
  statusCase('status-dirty-tree', scenarios['dirty-tree']),
  statusCase('status-conflict', scenarios.conflict),
  statusCase('status-unicode', unicodeChanges),
  statusCase('status-tracked', scenarios['tracked-branch']),
  statusCase('status-detached', scenarios.detached),
  statusCase('status-empty', scenarios.empty),
  statusCase('status-submodules', submoduleChanges),
  statusCase('status-renames-stash', stagedRename),
  statusCase('status-sha256', (b) =>
    scenarios.sha256(b).files({ 'README.md': 'changed\n', 'new.txt': 'new\n' }),
  ),
  // diff: raw + numstat and patches of the same changes
  ...diffCases('renames', scenarios.renames, (r) => [r.oid('a'), r.oid('c')]),
  ...diffCases('binary', scenarios.binary, (r) => [r.oid('a'), r.oid('b')]),
  ...diffCases('dirty-cached', scenarios['dirty-tree'], ['--cached']),
  ...diffCases('dirty-worktree', scenarios['dirty-tree'], []),
  ...diffCases('unicode', unicodeChanges, ['--cached']),
  ...diffCases('crlf', crlfChanges, (r) => [r.oid('a'), r.oid('b')]),
  ...diffCases('no-newline', noNewline, (r) => [r.oid('a'), r.oid('b')]),
  ...diffCases('modes', modes, (r) => [r.oid('a'), r.oid('b')]),
  ...diffCases('submodule', scenarios.submodules, (r) => [r.oid('a'), 'HEAD']),
  // Unmerged paths: `git diff` would print a combined (--cc) patch, so patches compare to HEAD.
  ...diffCases('conflict-head', scenarios.conflict, ['HEAD']),
  ...diffCases('conflict', scenarios.conflict, []).filter((c) => c.name.startsWith('raw-')),
  // repo discovery
  revParseCase('basic', scenarios.basic),
  revParseCase('subdir', scenarios.basic, (repo) => `${repo.path}/src`),
  revParseCase('bare', scenarios.bare),
  revParseCase('detached', scenarios.detached),
  revParseCase('unborn', scenarios.empty),
  revParseCase('sha256', scenarios.sha256),
  revParseCase('shallow', scenarios.shallow),
  revParseCase(
    'linked-worktree',
    scenarios.worktrees,
    (_repo, ctx) => `${ctx.root}/repos/rev-parse-linked-worktree-worktrees/wt-1`,
  ),
  {
    dir: 'repo',
    name: 'config-list',
    recipe: (b) =>
      scenarios
        .basic(b)
        .config('alias.multi', 'line one\nline two')
        .config('core.bare', 'false')
        .exec(['config', '--local', 'section.flag', 'true']),
    record: async (repo) => ({
      stdout: await run(repo, ['config', '--list', '-z', '--show-scope', '--show-origin']),
    }),
    parse: (inputs) => new ConfigListParser().parseAll(main(inputs)),
  },
  {
    dir: 'repo',
    name: 'worktree-list',
    recipe: scenarios.worktrees,
    record: async (repo) => ({
      stdout: await run(repo, ['worktree', 'list', '--porcelain', '-z']),
    }),
    parse: (inputs) => new WorktreeListParser().parseAll(main(inputs)),
  },
  {
    dir: 'repo',
    name: 'worktree-list-bare',
    recipe: scenarios.bare,
    record: async (repo) => ({
      stdout: await run(repo, ['worktree', 'list', '--porcelain', '-z']),
    }),
    parse: (inputs) => new WorktreeListParser().parseAll(main(inputs)),
  },
  {
    dir: 'repo',
    name: 'submodule-status',
    recipe: submoduleChanges,
    record: async (repo) => ({
      stdout: await run(repo, ['submodule', 'status']),
      gitmodules: await run(repo, ['config', '-z', '--file', '.gitmodules', '--list']),
    }),
    parse: (inputs) =>
      new SubmoduleStatusParser().parseAll(main(inputs), inputs['gitmodules'] ?? new Uint8Array()),
  },
  // objects
  {
    dir: 'objects',
    name: 'ls-tree-long',
    recipe: scenarios['unicode-paths'],
    record: async (repo) => ({
      stdout: await run(repo, ['ls-tree', '-z', '-r', '-t', '--long', 'HEAD']),
    }),
    ...streaming(() => new LsTreeParser()),
  },
  {
    dir: 'objects',
    name: 'ls-tree-submodule',
    recipe: scenarios.submodules,
    record: async (repo) => ({ stdout: await run(repo, ['ls-tree', '-z', 'HEAD']) }),
    ...streaming(() => new LsTreeParser()),
  },
  {
    dir: 'objects',
    name: 'ls-tree-sha256',
    recipe: scenarios.sha256,
    record: async (repo) => ({ stdout: await run(repo, ['ls-tree', '-z', '-r', 'HEAD']) }),
    ...streaming(() => new LsTreeParser()),
  },
  {
    dir: 'objects',
    name: 'ls-files-unicode',
    recipe: unicodeChanges,
    record: async (repo) => ({ stdout: await run(repo, ['ls-files', '-z']) }),
    ...streaming(() => new LsFilesParser()),
  },
  {
    dir: 'objects',
    name: 'ls-files-stage-conflict',
    recipe: scenarios.conflict,
    record: async (repo) => ({ stdout: await run(repo, ['ls-files', '-z', '--stage']) }),
    ...streaming(() => new LsFilesParser({ stage: true })),
  },
  {
    dir: 'objects',
    name: 'cat-file-batch',
    recipe: catFileRecipe,
    record: async (repo) => ({
      stdout: await run(repo, ['cat-file', '--batch'], { stdin: catFileStdin }),
    }),
    ...streaming(() => new CatFileBatchParser()),
  },
  {
    dir: 'objects',
    name: 'cat-file-batch-check',
    recipe: catFileRecipe,
    record: async (repo) => ({
      stdout: await run(repo, ['cat-file', '--batch-check'], { stdin: catFileStdin }),
    }),
    ...streaming(() => new CatFileBatchParser({ contents: false })),
  },
  {
    dir: 'objects',
    name: 'cat-file-binary',
    recipe: scenarios.binary,
    record: async (repo) => ({
      stdout: await run(repo, ['cat-file', '--batch'], {
        stdin: 'HEAD:image.png\nHEAD~1:image.png\n',
      }),
    }),
    ...streaming(() => new CatFileBatchParser()),
  },
  // format
  {
    dir: 'format',
    name: 'git-version',
    recipe: scenarios.empty,
    record: async (repo) => ({ stdout: await run(repo, ['--version']) }),
    parse: (inputs) => parseGitVersion(dec.decode(main(inputs))),
  },
];

/** Path placeholder used in recorded files (re-exported for tests that build paths). */
export { FIXTURE_ROOT };
