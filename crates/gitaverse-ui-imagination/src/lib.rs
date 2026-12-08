//! Gitaverse Imagination: a per-repository sketchbook.
//!
//! Users draw with a pen (Wacom and other tablets) or a mouse, and browse each repository's
//! drawings grouped into ideas. Everything lives in a hidden `.imagination/` folder at the
//! repository root that is committed with the code, so the file format is deterministic and
//! diff-friendly (see [`format`] and the crate README).
//!
//! | Module | What |
//! |---|---|
//! | [`model`] | notebooks, pages, layers, layer groups, vector strokes |
//! | [`format`] | notebooks: the deterministic writer and the reader |
//! | [`stack`] | the layer stack's planners: group, ungroup, move, duplicate, merge, flatten |
//! | [`fill`] | the paint bucket: a flood fill stored as run lengths |
//! | [`diff`] | comparing two versions of a drawing (the history's visual compare) |
//! | [`export`] | flattening without the layer cache: PNG export, history thumbnails |
//! | [`storage`] | the `.imagination/` folder through the injected `ImaginationFs`: catalog, create, rename, move, delete, save |
//! | [`smoothing`] | one-euro input filter, the curve through a stroke's points |
//! | [`feel`] | the pen pressure curve and its fit to a hand, the jitter filter and the pulled string, the tapers |
//! | [`steady`] | the averaging stabilizer: positions and pressures steadied along the stroke |
//! | [`hooks`] | hook removal: the backward skid at a stroke's tips |
//! | [`navigation`] | pen-only navigation: hand, zoom and rotate tools, the puck, snapping |
//! | [`prefs`] | the settings that follow the user: pressure curve, puck, brush presets |
//! | [`raster`] | stroke rasterization: the renders, the live stroke, fills |
//! | [`law`] | brush laws: width and tone over pressure, tilt and taper, per engine |
//! | [`outline`] | a stroke's spine: the curve flattened into round-cone spans |
//! | [`coverage`] | the exact per-pixel coverage of spans, and its resolve into colour |
//! | [`blur`] | box blur of RGBA pictures: the page spread's soft neighbours |
//! | [`minify`] | pictures shrunk by area averaging: the thumbnails and the zoomed-out canvas |
//! | [`cache`] | the memory-bounded layer cache (below / active / above composites) |
//! | [`history`] | undo and redo with a memory budget |
//! | [`transform`] | pan, zoom and rotation of the canvas view |
//! | [`color`] | HSV colour, recent colours |
//! | [`editor`] | the canvas editor's state machine (no GPUI) |
//! | [`pressure`] | pen pressure: the `XInput2` side channel (X11), the `NSEvent` monitor (macOS) and the speed-based fallback |
//! | [`pen_trace`] | `GITAVERSE_PEN_TRACE`: the pen pipeline's CSV trace, and its reader |
//! | [`keys`] | the editor's keys (the map is `gitaverse_ui_model::keyboard::imagination`) |
//! | [`demo`] | the demo repository's drawings |
//! | [`preview`] | the `preview.png` thumbnail |
//! | [`viewport`] | composites the canvas into the view's frame |
//! | [`detail`] | a zoomed-in view drawn from the vectors at screen resolution, in tiles |
//! | [`view`] | the GPUI view: gallery and editor |

mod airbrush;
pub mod blur;
pub mod cache;
pub mod color;
pub mod coverage;
pub mod demo;
pub mod detail;
pub mod diff;
pub mod editor;
pub mod export;
pub mod feel;
pub mod fill;
pub mod format;
mod grain;
pub mod history;
pub mod hooks;
pub mod keys;
pub mod law;
pub mod minify;
pub mod model;
pub mod navigation;
pub mod outline;
pub mod pen_trace;
mod pencil;
#[cfg(test)]
mod pencil_passes_tests;
pub mod prefs;
pub mod pressure;
pub mod preview;
#[cfg(test)]
mod probe;
pub mod raster;
pub mod smoothing;
pub mod stack;
pub mod steady;
pub mod storage;
pub mod transform;
pub mod view;
pub mod viewport;

pub use crate::editor::Editor;
pub use crate::model::{
    BrushKind, CanvasPreset, CanvasSize, Drawing, Dynamics, Engine, FillRegion, Group, GroupId,
    Layer, LayerEffect, Notebook, Page, PageId, PressureDrives, Rgb8, Stroke, StrokePoint,
    TaperLength,
};
pub use crate::storage::{Catalog, DrawingRef, Library};
pub use crate::view::ImaginationView;
