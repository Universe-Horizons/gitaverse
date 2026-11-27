//! An MCP server that draws with Gitaverse Imagination.
//!
//! An AI agent (or any MCP client) calls tools such as `stroke_path`, `strokes` and `render`
//! over stdio; the strokes go through Imagination's own [`Editor`] input path and the pictures
//! through its own viewport, so a drawing made here looks exactly like the same pen input in
//! the app, and `save` writes it into a repository's `.imagination/` folder in the app's format.
//! It needs no window and no display. The crate README has the setup for Claude Code.
//!
//! | Module | What |
//! |---|---|
//! | [`protocol`] | newline-delimited JSON-RPC 2.0: `initialize`, `ping`, `tools/list`, `tools/call` |
//! | [`tools`] | the tools' schemas, argument checks and actions |
//! | [`session`] | the editor, the brush state, rendering and saving |
//! | [`pen`] | pen samples and the timing of input given without timestamps |
//! | [`svg`] | SVG path data flattened into pen paths |
//! | [`png`] | PNG encoding, the scaled-down returned image, base64 |
//! | [`fs`] | Imagination's file access over `std::fs` |
//!
//! [`Editor`]: gitaverse_ui_imagination::Editor

pub mod fs;
pub mod pen;
pub mod png;
pub mod protocol;
pub mod session;
pub mod svg;
pub mod tools;

pub use crate::protocol::Server;
