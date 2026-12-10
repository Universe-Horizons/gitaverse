# gitaverse-code-evidence parity

Rust-only (no TypeScript package): the deterministic evidence extractor of "Analyse with Claude" (step S2 of the change-analysis plan; [ADR-0007](../../docs/management/decisions/0007-claude-change-analysis.md)). It has no TS test file rows. No crate depends on it yet; `app-analysis` (step S3) will.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `ids::EvId`, `EvKind` | `F`/`H`/`S`/`E`/`D` ids: parse, print, numeric order | `src/ids.rs` |
| `model` | `ChangedFile`, `Budget` (1 MiB per file, syn up to 512 KiB, 16 MiB in all, 5,000 symbols, 20,000 links), `Evidence` and its records, `EvidenceStats` | through the golden and budget tests |
| `extract_file`, `FileFacts` | one file: hunks with their changed line numbers, changed symbols, usage of the changed regions, dependent queries; syntax trees dropped (and proc-macro2's span source map emptied) before it returns, one side at a time | `tests/golden.rs`, `tests/score.rs`, `tests/budget.rs`, `tests/props.rs` |
| `link` | ids in a fixed order (files by path), symbol and link budgets, `tests_of`, links that resolve (same file, `use` from the package, package path, or a unique name in the package as `Heuristic`) | `tests/golden.rs` (two phases equal `extract`; shuffled input gives the same ids), `tests/budget.rs` (consistency, every limit) |
| `extract` | both phases | as above |
| `lang::rust` (private) | syn outline (items, members, containers, visibility, signature and body hashes over comment-blanked, layout-normalised text, renames by shape); usage (calls, method calls, macro calls and their argument tokens, capitalised paths, `use` trees, trait impls); the token scanner for a side that does not parse or is over `max_parse_bytes` | `src/lang/rust/tests.rs` (the scanner agrees with syn on items, lines and signatures), golden case `unparsable`, `tests/budget.rs` (scanner on `repo-bridge` finds syn's items) |
| `lang::lexer` (private) | comment and string masking (nested block comments, raw strings with any `#`, byte and C strings, character literals versus lifetimes), tokens, line index, hash and display forms, FNV-1a | `src/lang/lexer/tests.rs` with proptests (length and line breaks kept) |
| `lang::fallback` (private) | one `Other` symbol per hunk named from the hunk header; bare-token stoplist (`new`, `get`, `default`, … and names under four characters) | `src/lang/fallback.rs`, golden case `unknown-lang`, `tests/score.rs` (a symbol for every hunk) |
| `match_dependents`, `rank_dependents`, `assign_dependent_ids` | candidates in unchanged files: `impl … Trait for` (structural), qualified paths and imported names (qualified), bare names (never for stoplisted or short needles); never in comments or strings | `src/dependents/tests.rs` |
| `EXTRACTOR_VERSION` | 1; part of the analysis cache key | |

Golden corpus: `tests/golden/<case>/` holds `diff.patch` (as `git diff` prints it, with real paths), `old/` and `new/` (the whole files), `evidence.expected.json` (rewritten with `GOLDEN_RECORD=1`; review the diff) and `truth.txt` (the changed symbols a person listed, for `tests/score.rs`). Three cases are snapshots of this repository's history: `repo-bridge` (`crates/gitaverse-ui-model/src/bridge.rs` at b51c634), `repo-store-repos` (`store/repos.rs` at 7251c26) and `repo-ports-trait` (`read_ports.rs` at b29db2d, a trait change). The rest are synthetic: a trait signature change with a caller and an added test (`trait-signature`), a renamed function, a removed public struct, a macro-heavy file, a file that does not parse, a constant holding a fake key outside every hunk whose line becomes a hunk header (`secret-const`, for the S3 secret-scan test), and Kotlin, Lua, TypeScript and text files (`unknown-lang`). Tests never read git history. Symbol precision and recall over the Rust cases: 1.00 and 1.00 (threshold 0.98).

Memory: `benches/evidence_memory.rs` (testing.md §9.1).

Deviations from the plan (§S2):

- No `gitaverse-kernel` dependency: nothing in the crate needed it (as for `change-map`).
- `Budget` lives in `model.rs` (no separate `budget.rs`), and it has one more field, `max_parse_bytes` (512 KiB). syn's tree of 1 MiB of Rust alone takes 87 MB, so a syn-parsed 1 MiB file could not meet the 96 MB budget; larger files are read by the token scanner (`Heuristic`).
- syn has the `printing` feature as well (`Spanned` gives item spans), which pulls quote (already in the lock file); signature text is still sliced from the source.
- serde has the `rc` feature (the records hold `Arc<str>`).
- `DependentHit` carries its query's `needle`, which `rank_dependents` needs to prefer longer names.
- `ChangedFile::status` is `gitaverse_domain::DiffStatus` (the plan said `FileStatus`, a UI type).
- The memory scenario is a benchmark of this crate (`evidence_memory`, two scenarios in fresh processes) rather than a `measure-memory` scenario of the desktop app, which does not link the crate yet. "After drop" is reported, not budgeted (glibc keeps freed pages; `malloc_trim` needs `unsafe`); growth over repeated runs is budgeted instead.
- The golden cases use `<case>/evidence.expected.json` plus `old/`, `new/` and `diff.patch` with real paths, so multi-file cases can link across files.
