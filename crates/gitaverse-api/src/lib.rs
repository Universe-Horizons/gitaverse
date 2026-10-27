//! Gitaverse API boundary (layer L5): the port of `packages/api` (`@gitaverse/api`, module M-19).
//!
//! The rules every API crate follows (method registry, typed methods and events, envelope and
//! error mapping, validation, transports, the typed client) are in
//! `docs/documentation/rust-coding-standards.md` §14. This crate holds:
//!
//! - the shared contract of the method-group crates (`gitaverse-api-local`, `-remote`,
//!   `-rewrite`, `-hosting`, `-productivity`) and the host: [`Method`] and [`Event`] markers
//!   ([`api_method!`], [`api_event!`]), [`MethodGroup`] with [`RequestContext`] and
//!   [`EventSink`], [`Validate`] with the shared parameter rules of [`check`], [`Envelope`] and
//!   [`Payload`], [`ErrorDto`] with [`render_message`] (TS `renderMessage` of host-node), and
//!   the wire helpers of [`wire`] (binary columns, free-form [`JsonValue`], `$`-key escaping);
//! - [`ApiServer`] (validation, cancellation, correlation, event shaping and fan-out),
//!   [`ApiClient`] (typed calls, events), the [`Transport`] trait with [`InProcessTransport`]
//!   and [`ChannelTransport`], and the JSON codec ([`envelope_to_json`],
//!   [`envelope_from_json`]);
//! - the wire types of the read and app-state groups at the root under their TS names
//!   ([`RefsViewDto`], [`GraphRowsDto`], ...), their markers in [`methods`] and [`events`], the
//!   mappers in [`dto`], and the groups: [`read_methods`], [`app_state_methods`] and the `log`
//!   event bridge [`LogEventSink`].
//!
//! # Shape
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `Envelope`, `RequestMeta`, `isEnvelope`, `envelopeSchema` | [`Envelope`] (payloads are [`Payload`]), [`RequestMeta`], [`is_envelope`] |
//! | `Transport`, `ClientTransport`, `ServerTransport` | the [`Transport`] trait (`recv` replaces `onMessage`) |
//! | `InProcessTransport`, `InProcessOptions` (`clone`) | [`InProcessTransport`], [`InProcessOptions`] (`json`: the JSON codec instead of a structured clone) |
//! | `MessagePortTransport`, `MessagePortTransportOptions` | [`ChannelTransport`], [`ChannelOptions`] (JSON text frames) |
//! | `ApiServer`, `ApiServerDeps`, `DispatchOptions` | [`ApiServer`], [`ApiServerDeps`] (plus the host's [`Spawner`]), [`DispatchOptions`] |
//! | `ApiClient`, `ApiCallOptions`, `ApiClientOptions` | [`ApiClient`], [`ApiCallOptions`], [`ApiClientOptions`]; calls are [`ApiCall`] futures |
//! | `ApiMethods`, `ApiEvents`, `MethodTable`, `EventTable` | the marker types of [`methods`] and [`events`] |
//! | `defineMethod`, `MethodGroup`, `TypedMethodGroup` | [`MethodGroup::builder`] with typed handlers |
//! | `schemas` (zod) | serde types plus [`Validate`]; the shared `*Param` rules are [`check`] |
//! | `dto`, `graphRowsFromDto` | the [`dto`] module ([`dto::graph_rows_from_dto`]) |
//! | `wireJson`, `envelopeToJson`, `envelopeFromJson`, `toBase64`, `fromBase64` | [`wire`]: [`WireJson`], [`envelope_to_json`], [`envelope_from_json`], [`wire::to_base64`], [`wire::from_base64`] |
//! | `readMethods`, `readMethodNames`, `readEventNames` | [`read_methods`], [`READ_METHOD_NAMES`], [`READ_EVENT_NAMES`] |
//! | `appStateMethods`, `appStateMethodNames` | [`app_state_methods`], [`APPSTATE_METHOD_NAMES`] |
//! | `LogEventSink`, `LogSource` | [`LogEventSink`] (a kernel `LogSink`), [`LogSource`] |
//!
//! Deviations from TypeScript are listed in this crate's `PARITY.md`.

#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        reason = "plain emptiness assertions of the unit tests"
    )
)]

pub mod check;
mod client;
pub mod dto;
mod envelope;
mod error_dto;
mod event_shaper;
pub mod events;
mod groups;
mod json_safe;
mod method;
mod method_group;
pub mod methods;
mod schemas;
mod server;
mod strict;
mod transport;
mod validate;
pub mod wire;

pub use client::{ApiCall, ApiCallOptions, ApiClient, ApiClientOptions, ClientEvent, EventStream};
pub use envelope::{Envelope, Payload, RequestMeta, WireValue, is_envelope, js_len};
pub use error_dto::{ErrorDto, MessageDto, render_message};
pub use groups::{
    APPSTATE_EVENT_NAMES, APPSTATE_METHOD_NAMES, AppStateDeps, DoctorFn, LogEventSink, LogSource,
    READ_EVENT_NAMES, READ_METHOD_NAMES, ReadAvatars, ReadConfig, ReadDefaults, ReadDeps,
    ReadRegistry, ReadServices, app_state_methods, read_methods,
};
pub use json_safe::{to_json_object, to_json_safe};
pub use method::{EmptyParams, Event, Method, NoParams};
pub use method_group::{
    ApiLimits, ConnectionScope, EventEmitter, EventScope, EventSink, EventSpec,
    MAX_WINDOW_ROWS_LIMIT, MethodGroup, MethodGroupBuilder, MethodSpec, RequestContext,
    RequestParts, Spawner, StartFn, TaskFn,
};
pub use schemas::*;
#[doc(hidden)]
pub use serde as __serde;
pub use server::{ApiServer, ApiServerDeps, DispatchOptions};
pub use transport::{
    ChannelOptions, ChannelTransport, InProcessOptions, InProcessTransport, InvalidFrameFn,
    Transport,
};
pub use validate::{
    Issue, IssueCode, Issues, MAX_ISSUES, Validate, decode_params, decode_payload, invalid_params,
};
pub use wire::{
    JsonValue, TypedArray, TypedArrayKind, WireJson, envelope_from_json, envelope_to_json,
};
