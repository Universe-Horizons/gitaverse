/**
 * @git-averse/git-cli-parsers — pure, byte-level, chunk-safe parsers from git output to domain
 * records, plus the FormatSpec builder that produces the matching format strings (module M-05).
 * No `node:*` imports; nothing here spawns git.
 *
 * Notes and deviations from the plan's interface sketch (implementation-plan.md, M-05), kept
 * minimal:
 *
 * 1. Ports types are mirrored structurally (this package may import only kernel and domain):
 *    `FormatSpec` takes `FormatCapabilities` (`version`, `aheadBehindFormat`; every ports
 *    `GitCapabilities` satisfies it), `GitVersion` is declared here with the ports shape, and
 *    `OperationStateReader` takes an `OperationStateFileSystem` (`readText` + `stat` of
 *    `FileSystemPort`; any `FileSystemPort` satisfies it).
 * 2. `FormatSpec.forEachRef` also returns `atoms` (the requested `%(...)` atoms in order);
 *    `ForEachRefParser` is constructed with them. `enrich` takes `RefEnrichName[]`
 *    (`'annotation' | 'aheadBehindHead'`, the ports `RefEnrichField` union).
 * 3. `RevParseParser.parseAll(bytes, path, symbolicRef)` takes a third input, the stdout of
 *    `git symbolic-ref -q HEAD`: no single git command reports both the branch and the commit
 *    of HEAD for unborn, detached and bare repositories alike. `RevParseParser.args` /
 *    `symbolicRefArgs` are the exact commands (the first exits 1 for an unborn HEAD). The
 *    worktree root is `path` minus `--show-prefix` (`--show-toplevel` fails in bare
 *    repositories); `id` is the URI-encoded common git directory.
 * 4. `DiffLine.text` keeps the CR of a CRLF line ending (the marker and the LF are removed), so
 *    patches rebuilt from parsed lines (patch-algebra) are byte-exact even for mixed line endings;
 *    `FileDiff.eol` summarises the file.
 * 5. `StatusV2Parser.parseAll` options add `maxEntries` (sets `truncated`) and `remotes`
 *    (disambiguates `# branch.upstream`); `upstream` is omitted when git reports no ahead/behind
 *    (gone upstream). For unmerged entries `modes.head`/`modes.index` hold stages 2/3.
 * 6. `OperationStateReader` reports `git am` (`rebase-apply/applying`) as a non-interactive
 *    rebase: `RepositoryOperationState` has no `am` kind in Round 1. Like `git status`, it
 *    reports `rebase --merge` as interactive (git writes `rebase-merge/interactive` for it).
 *    Untracked directories (`? dir/`, `--untracked-files=normal`) lose the trailing `/` because
 *    `RepoRelativePath` normalises it away.
 * 7. `GraphRecordParser` options add `firstParent` (keep the first parent only; `isMerge` still
 *    reflects the full parent list). `CatFileBatchParser` takes `{ contents?, maxContentBytes? }`
 *    (`contents: false` for `--batch-check`; an object above the cap is consumed and its record
 *    keeps the first bytes with `truncated: true`, for `Blob.truncated`). `LsFilesParser` takes
 *    `{ stage? }` and yields `LsFilesEntry`. `CheckRefFormatParser` (from the plan's markdown
 *    card) parses `check-ref-format --normalize`. Streaming parsers expose `error` (the latched
 *    ParseError) besides `push`/`end`/`parseAll`.
 * 8. Combined diffs (`diff --cc`, `::` raw headers) are reported as ParseError; merge diffs use
 *    two-sided forms in Round 1. The `* Unmerged path <p>` lines of `diff --cached` during a
 *    conflict are `U` entries without hunks, matching the raw parser's `U` entries.
 */
export type { StreamingParser } from './internal/streaming.js';
export {
  FormatSpec,
  type ForEachRefAtom,
  type FormatCapabilities,
  type RecordFormat,
  type RefEnrichName,
  type RefRecordFormat,
} from './format/format-spec.js';
export { parseGitVersion, type GitVersion } from './format/git-version.js';
export { GraphRecordParser, type GraphRecordParserOptions } from './log/graph-record-parser.js';
export { CommitRecordParser, type CommitRecordParserOptions } from './log/commit-record-parser.js';
export { StashListParser } from './log/stash-list-parser.js';
export { FileHistoryParser } from './log/file-history-parser.js';
export { ForEachRefParser } from './refs/for-each-ref-parser.js';
export { CheckRefFormatParser } from './refs/check-ref-format-parser.js';
export {
  StatusV2Parser,
  type StatusV2Options,
  type StatusV2Result,
} from './status/status-v2-parser.js';
export {
  OperationStateReader,
  type OperationStateFileSystem,
} from './status/operation-state-reader.js';
export { DiffRawParser } from './diff/diff-raw-parser.js';
export { UnifiedDiffParser, type UnifiedDiffParserOptions } from './diff/unified-diff-parser.js';
export { RevParseParser, type DiscoveredRepository } from './repo/rev-parse-parser.js';
export { ConfigListParser } from './repo/config-list-parser.js';
export { WorktreeListParser } from './repo/worktree-list-parser.js';
export { SubmoduleStatusParser } from './repo/submodule-status-parser.js';
export { LsTreeParser } from './objects/ls-tree-parser.js';
export { LsFilesParser, type LsFilesEntry } from './objects/ls-files-parser.js';
export {
  CatFileBatchParser,
  type CatFileBatchParserOptions,
  type CatFileRecord,
} from './objects/cat-file-batch-parser.js';
export { cquotePath, unquoteCPath } from './text/c-quote.js';
export { Utf8StreamDecoder } from './text/utf8-stream-decoder.js';
