//! Gitaverse UI: the Universe commit graph.
//!
//! Port of the React component below (rust-port-plan.md §2, wave 6). The view renders from
//! `gitaverse_ui_model::AppState` through `gitaverse_ui_theme::StoreHandle`, calls the store's
//! actions, and takes every colour, font and metric from `gitaverse_ui_theme`
//! (rust-coding-standards.md §15).
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `src/components/graph/Universe.tsx` `Universe` | [`Universe`] ([`universe`] module) |
//! | `Universe.tsx` `tooltipPosition`, the tooltip JSX | [`tooltip::tooltip_position`], [`tooltip::tip_content`] |
//! | `Universe.tsx` render (layers, stars, labels, pills, halo, ticks, WIP node) | [`plan::plan_frame`] (pure), painted by the private `paint` module |
//! | (new) the visible-range index the 100k-commit graph needs | [`index::GraphIndex`] |
//!
//! Only what is on screen is planned, painted and laid out: [`index::GraphIndex`] answers
//! "which commits, edges and ticks cross these columns" without walking the history, so a
//! frame of a 100,000-commit history costs what a frame of the demo costs (the
//! `a_frame_of_a_hundred_thousand_commits_plans_only_the_viewport` unit test and the
//! `only_the_visible_part_of_a_hundred_thousand_commits_is_built` view test).

pub mod index;
mod mailbox;
pub mod metrics;
mod paint;
pub mod plan;
mod row;
pub mod tooltip;
pub mod universe;

pub use crate::universe::header::{loaded_suffix, zoom_label};
pub use crate::universe::lanes::LaneDrag;
pub use crate::universe::{Universe, least_height};
