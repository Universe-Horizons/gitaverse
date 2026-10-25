//! Text codecs (TS module M-07): pure encoding, EOL, MIME-sniffing and word-diff utilities.
//! Port of `packages/domain/src/text`.
//!
//! Notes carried over from the TypeScript barrel:
//!
//! - `IntralinePair` is defined here: `{ del_index, add_index, segments, similarity }`;
//!   `DiffLine` comes from the model.
//! - [`normalize_eol`] accepts only [`LineEnding::Lf`] or [`LineEnding::Crlf`]. [`decode_text`]
//!   strips one matching leading BOM.
//! - The Myers implementation is internal; [`word_diff`] and [`intraline_diff`] are its public
//!   faces, as in TypeScript.

mod encoding;
mod eol;
mod intraline;
mod myers;
mod sniff_mime;
mod word_diff;

pub use encoding::{
    DecodedText, EncodingDetection, TextEncodingName, decode_text, detect_encoding, encode_text,
    sniff_binary,
};
pub use eol::{EolStyle, LineEnding, detect_eol, normalize_eol};
pub use intraline::{IntralinePair, intraline_diff};
pub use sniff_mime::sniff_mime;
pub use word_diff::{Tokenizer, WordDiffOptions, WordDiffSegment, WordDiffSegmentKind, word_diff};
