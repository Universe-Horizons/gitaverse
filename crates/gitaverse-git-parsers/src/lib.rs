//! Gitaverse git output parsers (layer L4, pure): byte-level, chunk-safe streaming parsers from
//! git porcelain output to domain records, plus the [`FormatSpec`] builder that produces the
//! matching format strings.
//!
//! Port of `packages/git-cli-parsers` (`@gitaverse/git-cli-parsers`, module M-05), see
//! `docs/management/rust-port-plan.md`. This crate performs no I/O and spawns nothing; golden
//! tests read the corpora in `tests/golden/<dir>/` (recorded by the TypeScript suite and by
//! `cargo xtask golden-record`). Rules: `docs/documentation/rust-coding-standards.md`; deviations from
//! TypeScript are listed in this crate's `PARITY.md`.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `StreamingParser<T>` (`push`, `end`, `parseAll`, `error`) | [`StreamingParser`] with `type Record`; `end` and `parse_all` consume the parser |
//! | `new GraphRecordParser({ oidLen: 20 \| 32, batchSize, firstParent })` | [`GraphRecordParser::new`]`(`[`GraphRecordParserOptions`]`)` with an [`ObjectFormat`](gitaverse_domain::ObjectFormat); `Err(Internal)` for a zero batch size |
//! | `new ForEachRefParser(atoms)` (throws on a bad list) | [`ForEachRefParser::new`]`(&[ForEachRefAtom])` / [`ForEachRefParser::from_names`], `Err(Internal)` |
//! | `FormatSpec.forEachRef(caps, { enrich })` | [`FormatSpec::for_each_ref`]`(&caps, &[RefEnrichName])` |
//! | `RevParseParser.args`, `symbolicRefArgs` | [`RevParseParser::ARGS`], [`RevParseParser::SYMBOLIC_REF_ARGS`] |
//! | `StatusV2Result` (`Omit<WorkingTreeStatus, 'operation'>`) | [`StatusV2Result`] (same JSON shape) with `into_working_tree_status` |
//! | `DiscoveredRepository` (`RepositoryInfo & { head }`) | [`DiscoveredRepository`] `{ info, head }`, flattened in JSON |
//! | `CatFileRecord` (`kind: 'found' \| 'missing' \| 'ambiguous'`) | [`CatFileRecord`] enum; `content` is `Vec<u8>` |
//! | `OperationStateFileSystem` (`readText`, `stat`) | [`OperationStateFileSystem`] trait (`read_text`, `stat`) with `impl Future + Send` |
//! | `AbortSignal` in `CallOptions` | [`CallOptions`](gitaverse_kernel::CallOptions)`.cancel` |
//! | `unquoteCPath` → `{ path, lossy }` | [`unquote_c_path`] → [`UnquotedPath`] |
//!
//! Notes carried over from the TypeScript barrel:
//!
//! 1. Ports types are mirrored structurally (this crate may depend only on kernel, domain and
//!    graph): [`FormatSpec`] takes [`FormatCapabilities`] (`version`, `ahead_behind_format`),
//!    [`GitVersion`] has the ports shape, and [`OperationStateReader`] takes an
//!    [`OperationStateFileSystem`] (`read_text` + `stat` of `FileSystemPort`).
//! 2. [`FormatSpec::for_each_ref`] also returns `atoms` (the requested `%(...)` atoms in order);
//!    [`ForEachRefParser`] is constructed with them.
//! 3. [`RevParseParser::parse_all`]`(bytes, path, symbolic_ref)` takes the stdout of `git
//!    symbolic-ref -q HEAD` as a third input: no single git command reports both the branch and
//!    the commit of HEAD for unborn, detached and bare repositories alike. The worktree root is
//!    `path` minus `--show-prefix` (`--show-toplevel` fails in bare repositories); `id` is the
//!    URI-encoded common git directory.
//! 4. `DiffLine::text` keeps the CR of a CRLF line ending (the marker and the LF are removed),
//!    so patches rebuilt from parsed lines are byte-exact even for mixed line endings;
//!    `FileDiff::eol` summarises the file.
//! 5. [`StatusV2Options`] add `max_entries` (sets `truncated`) and `remotes` (disambiguates
//!    `# branch.upstream`); `upstream` is omitted when git reports no ahead/behind (gone
//!    upstream). For unmerged entries `modes.head`/`modes.index` hold stages 2/3.
//! 6. [`OperationStateReader`] reports `git am` (`rebase-apply/applying`) as a non-interactive
//!    rebase. Like `git status`, it reports `rebase --merge` as interactive (git writes
//!    `rebase-merge/interactive` for it). Untracked directories (`? dir/`) lose the trailing `/`
//!    because `RepoRelativePath` normalises it away.
//! 7. [`GraphRecordParserOptions`] add `first_parent` (keep the first parent only; `is_merge`
//!    still reflects the full parent list). [`CatFileBatchParserOptions`] has `contents` (false
//!    for `--batch-check`) and `max_content_bytes` (an object above the cap is consumed and its
//!    record keeps the first bytes with `truncated: true`). [`LsFilesParser`] takes
//!    [`LsFilesParserOptions`] and yields [`LsFilesEntry`]. [`CheckRefFormatParser`] parses
//!    `check-ref-format --normalize`. Streaming parsers expose `error` (the latched
//!    `ParseError`) besides `push`/`end`/`parse_all`.
//! 8. Combined diffs (`diff --cc`, `::` raw headers) are reported as `ParseError`; merge diffs
//!    use two-sided forms. The `* Unmerged path <p>` lines of `diff --cached` during a conflict
//!    are `U` entries without hunks, matching the raw parser's `U` entries.

mod diff;
mod format;
mod internal;
mod log;
mod objects;
mod refs;
mod repo;
mod status;
mod text;

#[cfg(test)]
mod props;
#[cfg(test)]
mod test_util;

pub use diff::{DiffRawParser, UnifiedDiffParser, UnifiedDiffParserOptions};
pub use format::{
    FOR_EACH_REF_ATOMS, ForEachRefAtom, FormatCapabilities, FormatSpec, GitVersion, RecordFormat,
    RefEnrichName, RefRecordFormat, parse_git_version,
};
pub use internal::streaming::StreamingParser;
pub use log::{
    CommitRecordParser, CommitRecordParserOptions, DEFAULT_GRAPH_BATCH_SIZE, FileHistoryParser,
    GraphRecordParser, GraphRecordParserOptions, StashListParser,
};
pub use objects::{
    CatFileBatchParser, CatFileBatchParserOptions, CatFileRecord, LsFilesEntry, LsFilesParser,
    LsFilesParserOptions, LsTreeParser, ObjectType,
};
pub use refs::{CheckRefFormatParser, ForEachRefParser};
pub use repo::{
    ConfigListParser, DiscoveredRepository, RevParseParser, SubmoduleStatusParser,
    WorktreeListParser,
};
pub use status::{
    OperationStateFileSystem, OperationStateReader, StateFileKind, StatusV2Options, StatusV2Parser,
    StatusV2Result,
};
pub use text::{UnquotedPath, Utf8StreamDecoder, cquote_path, unquote_c_path};
