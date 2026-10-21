/**
 * git-cli-engine/blame (module M-41, 0.6, F-034): `BlamePort` over `git blame --porcelain`.
 *
 * Public API: {@link BlamePort}, {@link BlameHunk}, {@link BlameOptions},
 * {@link BlamePorcelainParser} (incremental, chunk-invariant parser), {@link createGitCliBlame}
 * (the port with its cache), {@link BlameCache}.
 *
 * Notes and deviations from the plan's sketch, kept minimal:
 *
 * 1. `BlamePort`, `BlameHunk` and `BlameOptions` live here: `@git-averse/ports` and
 *    `@git-averse/domain` (frozen after Round 1) do not define them and this module may only
 *    edit its own directory. The lead can move the types verbatim.
 * 2. The parser class sits in this module, not in `git-cli-parsers`, for the same reason. It
 *    implements `StreamingParser<BlameHunk>` (`push`/`end`) and adds `parseAll` and `error`.
 * 3. `--porcelain` (file order, content included) is used rather than `--incremental`: the
 *    latter emits hunks in discovery order without content, which is not a usable stream.
 *    git prints porcelain entries once blaming finished, so hunks arrive at the end of the
 *    run; the parser itself is incremental and bounded by the largest entry.
 * 4. Rename following is git's: blame walks history across renames and each hunk reports the
 *    file's name at its commit (`path`) and the previous version (`previous`).
 * 5. The cache is keyed by (repository id and common dir, resolved commit id, path, flags):
 *    the revision is resolved with one `rev-parse --verify <rev>^{commit}` first, so moving
 *    refs are never stale. A full object id skips that call.
 * 6. Line content keeps a CR of CRLF endings and is decoded as lossy UTF-8; a BOM at the start
 *    of the first line is preserved.
 * 7. `blame` does not accept `--end-of-options`; the command builder omits it for this
 *    subcommand and the revision/path are protected by the `Revspec` brand and `--`.
 */
export type { BlameHunk, BlameOptions, BlamePort } from './types.js';
export { BlamePorcelainParser } from './porcelain-parser.js';
export { BlameCli, blameCommand } from './blame-cli.js';
export { BlameCache, CachingBlamePort, defaultBlameCacheBytes } from './cache.js';
export { createGitCliBlame, type GitCliBlame, type GitCliBlameDeps } from './engine.js';
