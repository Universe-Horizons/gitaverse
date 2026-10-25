//! The streaming parser contract and the state machine every streaming parser shares. Port of
//! `internal/streaming.ts`.

use gitaverse_kernel::{AppError, Result};

/// A chunk-safe, incremental parser (Streaming iterator pattern).
///
/// Feed stdout chunks with [`push`](Self::push), which returns the records completed by that
/// chunk; [`end`](Self::end) flushes the rest and reports the outcome. The output does not depend
/// on how the input is chunked (property-tested with 1-byte chunks and splits inside multi-byte
/// UTF-8 sequences). After a parse error `push` returns no more records and `end` returns
/// `Err(ParseError)`; records returned before the error remain valid (the stream completes with
/// `partial`). Cancellation is the caller's: stop pushing and drop the parser.
///
/// `end` and [`parse_all`](Self::parse_all) consume the parser, so pushing after the end or
/// ending twice (programmer errors that TypeScript checks at runtime) cannot be written.
pub trait StreamingParser {
    /// The record type the parser produces.
    type Record;

    /// Consumes one chunk and returns the records it completed (none after a parse error).
    /// An empty chunk is ignored.
    fn push(&mut self, chunk: &[u8]) -> Vec<Self::Record>;

    /// Flushes the input and returns the remaining records.
    ///
    /// # Errors
    ///
    /// The first `ParseError` met while parsing (the input did not match the grammar, or it
    /// ended inside a record).
    fn end(self) -> Result<Vec<Self::Record>>
    where
        Self: Sized;

    /// The first parse error, once one occurred (callers may stop feeding early).
    fn error(&self) -> Option<&AppError>;

    /// Parses a complete output in one call. Must be called on a fresh parser.
    ///
    /// # Errors
    ///
    /// `ParseError` when the output does not match the grammar; `Internal` when the parser has
    /// already been fed.
    fn parse_all(self, bytes: &[u8]) -> Result<Vec<Self::Record>>
    where
        Self: Sized;
}

/// Where a grammar emits records and latches its first error.
#[derive(Debug)]
pub(crate) struct Sink<T> {
    out: Vec<T>,
    error: Option<AppError>,
}

impl<T> Sink<T> {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            error: None,
        }
    }

    /// Adds a completed record.
    pub(crate) fn emit(&mut self, record: T) {
        self.out.push(record);
    }

    /// Latches `e` (the first error wins) and returns false, for use as a splitter callback.
    pub(crate) fn fail(&mut self, e: AppError) -> bool {
        if self.error.is_none() {
            self.error = Some(e);
        }
        false
    }

    /// Latches the error of `r`, if any; returns whether parsing may continue.
    pub(crate) fn check(&mut self, r: Option<AppError>) -> bool {
        match r {
            Some(e) => self.fail(e),
            None => true,
        }
    }

    pub(crate) fn failed(&self) -> bool {
        self.error.is_some()
    }
}

/// The grammar-specific part of a streaming parser.
pub(crate) trait Grammar {
    type Record;

    /// Consumes one chunk; emits complete records and fails on errors.
    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<Self::Record>);

    /// Called once at end of input (when no error occurred).
    fn finish(&mut self, sink: &mut Sink<Self::Record>);
}

/// Shared state machine of every streaming parser: latched error, single use, `parse_all`.
#[derive(Debug)]
pub(crate) struct Driver<G: Grammar> {
    grammar: G,
    sink: Sink<G::Record>,
    started: bool,
}

impl<G: Grammar> Driver<G> {
    pub(crate) fn new(grammar: G) -> Self {
        Self {
            grammar,
            sink: Sink::new(),
            started: false,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Vec<G::Record> {
        self.started = true;
        if self.sink.failed() || chunk.is_empty() {
            return Vec::new();
        }
        self.grammar.feed(chunk, &mut self.sink);
        self.drain()
    }

    pub(crate) fn end(mut self) -> Result<Vec<G::Record>> {
        if !self.sink.failed() {
            self.grammar.finish(&mut self.sink);
        }
        match self.sink.error {
            Some(e) => Err(e),
            None => Ok(self.sink.out),
        }
    }

    pub(crate) fn error(&self) -> Option<&AppError> {
        self.sink.error.as_ref()
    }

    pub(crate) fn parse_all(mut self, bytes: &[u8]) -> Result<Vec<G::Record>> {
        if self.started {
            return Err(AppError::internal(
                "parse_all must be called on a fresh parser",
            ));
        }
        let mut records = self.push(bytes);
        records.extend(self.end()?);
        Ok(records)
    }

    fn drain(&mut self) -> Vec<G::Record> {
        std::mem::take(&mut self.sink.out)
    }
}

/// Implements [`StreamingParser`] for a struct with a `driver: Driver<_>` field.
macro_rules! impl_streaming_parser {
    ($name:ty, $record:ty) => {
        impl $crate::StreamingParser for $name {
            type Record = $record;

            fn push(&mut self, chunk: &[u8]) -> Vec<$record> {
                self.driver.push(chunk)
            }

            fn end(self) -> ::gitaverse_kernel::Result<Vec<$record>> {
                self.driver.end()
            }

            fn error(&self) -> Option<&::gitaverse_kernel::AppError> {
                self.driver.error()
            }

            fn parse_all(self, bytes: &[u8]) -> ::gitaverse_kernel::Result<Vec<$record>> {
                self.driver.parse_all(bytes)
            }
        }
    };
}
pub(crate) use impl_streaming_parser;
