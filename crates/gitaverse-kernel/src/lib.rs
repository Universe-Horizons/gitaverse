//! Gitaverse kernel (layer L0): the dependency-free primitives every other crate uses.
//!
//! Port of the TypeScript package `packages/kernel` (`@gitaverse/kernel`), see
//! `docs/management/rust-port-plan.md` and ADR-0004. Contents, mirroring the TS barrel:
//!
//! - [`AppError`] with [`ErrorCode`] (same codes as the TS string union), [`Message`], the
//!   redacting builder and the [`Result`] alias; [`ResultStream`] with a [`StreamSummary`]
//!   completion.
//! - [`Secret`] newtype, [`redact`] and [`redact_value`].
//! - Cancellation: [`CancellationToken`] (port of `AbortSignal` + `linkSignals`, `timeoutSignal`,
//!   `onAbort`, `throwIfAborted`), [`CallOptions`], [`Priority`], RAII [`Release`] guards.
//! - [`EventBus`], [`Lru`], [`ByteBudget`]/[`ByteBoundedLru`], [`SingleValueCache`],
//!   [`SingleFlight`], [`YieldEvery`], [`Metrics`], [`TimerSource`], [`deferred`], [`invariant`].
//! - Logging is the `tracing` facade (no kernel `Logger` type). [`RedactingSubscriber`] is the
//!   port of `createLogger`: hosts install it so every record is redacted before its
//!   [`LogSink`]s see it (coding standards §8).
//!
//! Rules: `docs/documentation/rust-coding-standards.md`.

mod assert;
mod byte_budget;
mod call_options;
mod cancel;
mod deferred;
pub mod env;
mod error;
mod event_bus;
mod linked_map;
mod logging;
mod lru;
mod metrics;
mod release;
mod result;
mod result_stream;
mod secret;
mod single_flight;
mod single_value_cache;
mod wake;
mod yield_every;

#[cfg(test)]
mod surface_tests;
#[cfg(test)]
mod test_util;

pub use assert::invariant;
pub use byte_budget::{
    Attachment, ByteBoundedLru, ByteBudget, ByteBudgetSlice, ByteConsumer, ConsumerId,
};
pub use call_options::{BoxFuture, BoxStream, CallOptions, Priority, TimerSource};
pub use cancel::{CancellationToken, LinkedToken, TimeoutToken};
pub use deferred::{Deferred, Resolver, deferred};
pub use error::{
    AppError, DetailValue, ERROR_CODES, ErrorCause, ErrorCode, ErrorDetails, Message, MessageParam,
    STDERR_TAIL_MAX,
};
pub use event_bus::EventBus;
pub use logging::{LOG_LEVELS, LogLevel, LogOptions, LogRecord, LogSink, RedactingSubscriber};
pub use lru::Lru;
pub use metrics::{Counter, Histogram, Metrics, NoopMetrics, Tags};
pub use release::Release;
pub use result::Result;
pub use result_stream::{Completion, PushFuture, Pusher, ResultStream, StreamSummary};
pub use secret::{REDACTED, Secret, SecretRegistry, redact, redact_value};
pub use single_flight::{SingleFlight, SingleFlightCall};
pub use single_value_cache::{CachedValue, GenerationVector, SingleValueCache};
pub use yield_every::YieldEvery;
