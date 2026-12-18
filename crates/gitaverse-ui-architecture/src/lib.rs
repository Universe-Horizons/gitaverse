//! Gitaverse UI: the Architecture view (Rust addition, F-197;
//! [ADR-0009](../../../docs/management/decisions/0009-repository-architecture.md)).
//!
//! Architecture is a second view of a repository or folder tab: the outline of every part by
//! kind, the diagrams (Overview, Context, Containers, Components, Data, Flows, CI/CD) in the
//! colours of the ten kinds with their legend, and the details of the selected part with its
//! evidence. With a Since baseline every part, link and row that is new, changed or removed
//! says so with a badge and its border's colour (a removed part stays in place, greyed and
//! hatched), a part added in the last 90 days glows and shows its age, and a change of Since
//! moves the picture through a transition. The view renders `gitaverse_ui_model::AppState::active_architecture` through
//! `gitaverse_ui_theme::StoreHandle` and calls the store's actions; everything it shows (the
//! layout, the routes, the highlight, the frames of what moves, the texts) is computed by
//! `gitaverse_ui_model::architecture` and every colour comes from `gitaverse_ui_theme`
//! (`Theme::arch_color`), rust-coding-standards.md §15.1. `gitaverse-desktop` puts it in the
//! window instead of the tab's usual content while it is shown.
//!
//! The crate has five views, because GPUI renders a notified view again together with every
//! view above it and reuses a child view embedded with `.cached(..)` (ui-spec.md section 15.12):
//!
//! - [`ArchitectureView`], the shell: the split, the pane head, the thin bar, the legend and the
//!   privacy line. It is above the others and renders with them, so it stays small.
//! - [`ArchOutline`], [`ArchDiagram`] and [`ArchDetails`]: cached views that observe the store
//!   themselves, so that a tick of the dots never renders them.
//! - [`ArchDots`]: the dots that run along the links, laid over the diagram beside it (never
//!   inside it), with the only timer of the view; it rests ten seconds after the last touch.

mod changes;
mod details;
mod diagram;
mod dots;
mod labels;
mod outline;
mod paint;
mod sizes;
mod view;

pub use crate::details::ArchDetails;
pub use crate::diagram::ArchDiagram;
pub use crate::dots::{ArchDots, PaintedDot};
pub use crate::labels::color_tag;
pub use crate::outline::ArchOutline;
pub use crate::view::ArchitectureView;
