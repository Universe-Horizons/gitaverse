//! The method groups of this crate: `read` (queries, repositories, graph, app), `appstate` and
//! the `log` event bridge. Ports of `packages/api/src/groups`.

mod appstate;
mod conversions;
mod log_events;
mod read;

pub use appstate::{APPSTATE_EVENT_NAMES, APPSTATE_METHOD_NAMES, AppStateDeps, app_state_methods};
pub use log_events::{LogEventSink, LogSource};
pub use read::{
    DoctorFn, READ_EVENT_NAMES, READ_METHOD_NAMES, ReadAvatars, ReadConfig, ReadDefaults, ReadDeps,
    ReadRegistry, ReadServices, read_methods,
};
