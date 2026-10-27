//! Gitaverse application layer (L3), search: the command palette's fuzzy index over branches,
//! tags, files, commands, repositories, worktrees, profiles and settings (F-134), and the author
//! and team grouping behind the graph's author filter (F-013).
//!
//! Port of `packages/application/src/search` (TS module M-42). The TypeScript package
//! `packages/application` is split into one crate per module directory so that the modules can be
//! ported in parallel (rust-port-plan.md §5, wave 4); `gitaverse-application` re-exports them all.
//! The rules every module follows are in rust-coding-standards.md §13.
//!
//! Depends on the module crates `gitaverse-app-commands`, `gitaverse-app-queries`,
//! `gitaverse-app-session` (the TS imports of `../<module>/index.js`), and only on their public
//! items.
//!
//! This crate does no I/O: files, processes, time and the environment come from the ports
//! (`clippy.toml` bans the `std` I/O APIs).
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `SearchIndex`, `searchLimit`, `SearchIndexOptions`, `ProviderFailure`, `RebuildReport` | [`SearchIndex`], [`SEARCH_LIMIT`] ([`SearchLimit`]), [`SearchIndexOptions`], [`ProviderFailure`], [`RebuildReport`] |
//! | `SearchEntry`, `SearchHit`, `SearchKind`, `searchKinds`, `SearchQueryOptions`, `SearchSession` | same names, [`SEARCH_KINDS`]; a hit holds its entry in [`SearchHit::entry`] (serialised inline); the query option `where` is [`SearchQueryOptions::filter`] |
//! | `SearchProvider` (`scope: 'global' \| 'repo'`, optional `subscribe`) | trait [`SearchProvider`] ([`SearchScope`]; `subscribe` returns `None` when the provider reports no changes) |
//! | `searchSpec` (`spec`, `and`, `or`, `not`, `kindIs`, `inRepoOrGlobal`, `idStartsWith`), `SearchSpec` | module [`search_spec`], trait [`SearchSpec`], [`DynSpec`] |
//! | `foldText`, `fuzzyMatch`, `queryTokens`, `FuzzyMatch`, `MatchRange` | [`fold_text`], [`fuzzy_match`], [`query_tokens`] ([`QueryToken`]), [`FuzzyMatch`], [`MatchRange`] (UTF-16 code unit offsets, as in TS) |
//! | `branchProvider`, `tagProvider`, `fileProvider`, `commandProvider`, `repoProvider`, `worktreeProvider`, `listProvider` | same names in snake case, returning `Arc<dyn SearchProvider>` |
//! | `Pick<RefsService, 'list'>`, `Pick<CommandRegistry, 'list'>`, `RegistryView` | traits [`RefsSource`], [`CommandList`], [`RegistryView`] ([`RegistryViewEvent`]), implemented by the real services |
//! | `FileProviderOptions.list`, `CommandProviderOptions.titleOf`, `ListProviderOptions.entries`/`subscribe` | trait [`FileLister`], [`CommandTitle`], [`ListEntries`] ([`SyncEntries`], [`AsyncEntries`]), [`ListSubscribe`] |
//! | `defaultMaxFiles`, `defaultMaxAuthorCommits` | [`DEFAULT_MAX_FILES`], [`DEFAULT_MAX_AUTHOR_COMMITS`] |
//! | `AuthorIndex`, `AuthorIndexOptions`, `AuthorGroup`, `AuthorSample`, `AuthorTeam`, `AuthorTeamGroup` | same names ([`AuthorGroups`] for the shared group lists, [`AuthorTeamsSource`] for `teams`) |
//! | `groupAuthors`, `resolveTeam`, `emailKey`, `nameKey`, `escapeRegex` | [`group_authors`], [`resolve_team`], [`email_key`], [`name_key`], [`escape_regex`] |
//!
//! # Background work
//!
//! TypeScript refreshes providers and reloads authors with `void` promises. Libraries never
//! spawn (rust-coding-standards.md §9, §13.2): that work goes to each index's task set, which a
//! host drives with [`SearchIndex::run`] / [`AuthorIndex::run`]; `when_idle` drives it until
//! none is left (TS `whenIdle`). `register` and `attach` return a kernel `Release` guard that
//! removes the provider or stops following when released or dropped; `detach()` keeps it, as a
//! TS caller that ignores the returned `Release` does.
//!
//! # Items other crates need beyond the TS barrel
//!
//! None: dependants import only the items of the TS barrel (`index.ts`), which this crate
//! re-exports at its root under their Rust names (rust-coding-standards.md §4). The traits and
//! aliases of the table above are the Rust forms of TS structural types in that barrel.
//! [`base_name`] is public as in `providers.ts`, though the TS barrel leaves it out.
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        reason = "plain emptiness assertions in tests, as in gitaverse-testing"
    )
)]

mod author_index;
mod fuzzy;
mod join;
mod providers;
mod search_index;
mod spec;
mod text;
mod types;

pub use author_index::{
    AuthorGroup, AuthorGroups, AuthorIndex, AuthorIndexOptions, AuthorSample, AuthorTeam,
    AuthorTeamGroup, AuthorTeamsSource, DEFAULT_MAX_AUTHOR_COMMITS, email_key, escape_regex,
    group_authors, name_key, resolve_team,
};
pub use fuzzy::{FuzzyMatch, MatchRange, QueryToken, fold_text, fuzzy_match, query_tokens};
pub use providers::{
    AsyncEntries, CommandList, CommandProviderOptions, CommandTitle, DEFAULT_MAX_FILES, FileLister,
    FileProviderOptions, ListEntries, ListProviderOptions, ListSubscribe, RefsSource, RegistryView,
    RegistryViewEvent, SyncEntries, base_name, branch_provider, command_provider, file_provider,
    list_provider, repo_provider, tag_provider, worktree_provider,
};
pub use search_index::{
    ProviderFailure, RebuildReport, SEARCH_LIMIT, SearchIndex, SearchIndexOptions, SearchLimit,
};
pub use spec::{DynSpec, SearchSpec, search_spec};
pub use types::{
    ChangeCallback, SEARCH_KINDS, SearchEntry, SearchHit, SearchKind, SearchProvider,
    SearchQueryOptions, SearchScope, SearchSession,
};
