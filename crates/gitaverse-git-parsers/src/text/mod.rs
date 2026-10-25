//! Text helpers: C-quoted paths and the streaming UTF-8 decoder. Port of `src/text`.

mod c_quote;
mod utf8_stream_decoder;

pub(crate) use c_quote::quoted_length;
pub use c_quote::{UnquotedPath, cquote_path, unquote_c_path};
pub use utf8_stream_decoder::Utf8StreamDecoder;
