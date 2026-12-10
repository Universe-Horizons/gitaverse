//! Gitaverse UI: the Architecture view (Rust addition, F-197;
//! [ADR-0009](../../../docs/management/decisions/0009-repository-architecture.md)).
//!
//! Architecture is a second view of a repository or folder tab: the outline of every part by
//! kind, the diagrams (Overview, Context, Containers, Components, Data, Flows, CI/CD) in the
//! colours of the ten kinds with their legend, and the details of the selected part with its
//! evidence. The view renders `gitaverse_ui_model::AppState::active_architecture` through
//! `gitaverse_ui_theme::StoreHandle` and calls the store's actions; everything it shows (the
//! layout, the routes, the highlight, the texts) is computed by `gitaverse_ui_model::architecture`
//! and every colour comes from `gitaverse_ui_theme` (`Theme::arch_color`), rust-coding-standards.md
//! §15.1. `gitaverse-desktop` puts it in the window instead of the tab's usual content while it
//! is shown.

mod view;

pub use crate::view::ArchitectureView;
