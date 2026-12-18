//! Gitaverse application layer (L3): one dependency for the API and the hosts.
//!
//! Port of the barrel `packages/application/src/index.ts`, which re-exports the fifteen module
//! barrels and defines nothing itself. The TypeScript package is split into one crate per module
//! directory (rust-port-plan.md §2, wave 4) so that the modules can be ported in parallel. This
//! facade re-exports each crate as a module named after its TypeScript directory, and every
//! crate's root items at its own root, in the order of `index.ts` (TS `export * from
//! './<module>/index.js'`).
//!
//! Root names stay unique across the module crates, as TypeScript requires for `export *`:
//! `ambiguous_glob_reexports` is denied below, so a clash fails the build. Items the module
//! crates export beyond their TS barrels for `gitaverse-application-testing` (for example
//! `commands::command_engine`) are root items of their crates and so also reachable here; they
//! are documented as such in those crates.
//!
//! `analysis` ("Analyse with Claude", a Rust addition with no TypeScript module) is re-exported
//! as a module only: its record names (`Phase`, `Mark`, `Cuts`, ...) are generic, and nothing in
//! TypeScript expects them at the root. `architecture` (the architecture of a repository or a
//! folder, a Rust addition, ADR-0009) is re-exported the same way, for the same reason (`Phase`,
//! `Excerpt`, `SavedFile`, ...); its model is `architecture::model`.
//!
//! Tests: `tests/barrels.rs` holds the package-barrel halves of the module barrel tests
//! (`integrations`, `settings`, `workspaces`), which the module crates cannot run because they
//! cannot depend on this facade.

#![deny(ambiguous_glob_reexports)]

pub use gitaverse_app_analysis as analysis;
pub use gitaverse_app_appstate as appstate;
pub use gitaverse_app_architecture as architecture;
pub use gitaverse_app_commands as commands;
pub use gitaverse_app_files as files;
pub use gitaverse_app_integrations as integrations;
pub use gitaverse_app_local as local;
pub use gitaverse_app_maintenance as maintenance;
pub use gitaverse_app_queries as queries;
pub use gitaverse_app_remote as remote;
pub use gitaverse_app_rewrite as rewrite;
pub use gitaverse_app_search as search;
pub use gitaverse_app_session as session;
pub use gitaverse_app_settings as settings;
pub use gitaverse_app_signing as signing;
pub use gitaverse_app_terminal as terminal;
pub use gitaverse_app_workspaces as workspaces;

pub use gitaverse_app_appstate::*;
pub use gitaverse_app_commands::*;
pub use gitaverse_app_files::*;
pub use gitaverse_app_integrations::*;
pub use gitaverse_app_local::*;
pub use gitaverse_app_maintenance::*;
pub use gitaverse_app_queries::*;
pub use gitaverse_app_remote::*;
pub use gitaverse_app_rewrite::*;
pub use gitaverse_app_search::*;
pub use gitaverse_app_session::*;
pub use gitaverse_app_settings::*;
pub use gitaverse_app_signing::*;
pub use gitaverse_app_terminal::*;
pub use gitaverse_app_workspaces::*;

#[cfg(test)]
mod tests {
    #[test]
    fn re_exports_the_session_types_at_the_root_and_as_a_module() {
        assert_eq!(
            super::SessionVisibility::Hidden,
            super::session::SessionVisibility::Hidden
        );
    }
}
