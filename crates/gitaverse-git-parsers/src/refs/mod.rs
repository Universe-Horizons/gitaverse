//! Ref parsers: `for-each-ref` and `check-ref-format`. Port of `src/refs`.

mod check_ref_format_parser;
mod for_each_ref_parser;

pub use check_ref_format_parser::CheckRefFormatParser;
pub use for_each_ref_parser::ForEachRefParser;
