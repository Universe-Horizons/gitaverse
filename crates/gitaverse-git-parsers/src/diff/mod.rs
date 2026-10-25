//! Diff parsers: raw + numstat and unified patches. Port of `src/diff`.

mod diff_raw_parser;
mod unified_diff_parser;

pub use diff_raw_parser::DiffRawParser;
pub use unified_diff_parser::{UnifiedDiffParser, UnifiedDiffParserOptions};
