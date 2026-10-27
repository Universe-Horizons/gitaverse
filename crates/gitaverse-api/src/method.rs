//! Typed methods and events: one marker type per TS method or event name.
//!
//! The marker carries the wire name ([`Method::NAME`], byte-identical to TS) and the serde
//! types of the parameters and result (or the event payload). The server registry stores
//! handlers erased by name; the client is typed per call (`client.call::<ReposOpen>(..)`), so
//! the TS `ApiMethods`/`HostMethods` tables become the set of marker types
//! (rust-coding-standards.md §14.2).

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::validate::{Issues, Validate};

/// A method of the API (TS `ApiMethods[K]`).
pub trait Method: Send + Sync + 'static {
    /// The wire name, identical to TS (`"repos.open"`).
    const NAME: &'static str;
    /// The parameters (TS `z.infer` of the params schema), validated by the server.
    type Params: Serialize
        + DeserializeOwned
        + Validate
        + Clone
        + fmt::Debug
        + Send
        + Sync
        + 'static;
    /// The result (TS `z.infer` of the result schema).
    type Result: Serialize + DeserializeOwned + Clone + fmt::Debug + Send + Sync + 'static;
}

/// An event of the API (TS `ApiEvents[K]`).
pub trait Event: Send + Sync + 'static {
    /// The wire name, identical to TS (`"repo.changed"`).
    const NAME: &'static str;
    /// The payload (TS `z.infer` of the event schema).
    type Payload: Serialize + DeserializeOwned + Clone + fmt::Debug + Send + Sync + 'static;
}

/// The parameters of a method that takes none (TS `z.object({}).strict()`, the `noParams`
/// of the read group and most groups): serialises as `{}` and refuses unknown keys and `null`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

impl Validate for NoParams {
    fn validate(&self, _issues: &mut Issues) {}
}

/// The parameters of a method that takes none and ignores unknown keys (TS non-strict
/// `z.object({})`, e.g. the `noParams` of the hosting group): serialises as `{}`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmptyParams {}

impl Validate for EmptyParams {
    fn validate(&self, _issues: &mut Issues) {}
}

/// Declares method marker types.
///
/// ```
/// use gitaverse_api::{NoParams, api_method};
///
/// api_method! {
///     /// `app.version`: the core's name and version.
///     pub AppVersion = "app.version" (NoParams) -> String;
/// }
/// assert_eq!(<AppVersion as gitaverse_api::Method>::NAME, "app.version");
/// ```
#[macro_export]
macro_rules! api_method {
    ($($(#[$meta:meta])* $vis:vis $marker:ident = $name:literal ($params:ty) -> $result:ty;)+) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
            $vis struct $marker;

            impl $crate::Method for $marker {
                const NAME: &'static str = $name;
                type Params = $params;
                type Result = $result;
            }
        )+
    };
}

/// Declares event marker types.
///
/// ```
/// use gitaverse_api::api_event;
///
/// api_event! {
///     /// `journal.changed`: the undo journal of a repository changed.
///     pub JournalChanged = "journal.changed" (String);
/// }
/// assert_eq!(<JournalChanged as gitaverse_api::Event>::NAME, "journal.changed");
/// ```
#[macro_export]
macro_rules! api_event {
    ($($(#[$meta:meta])* $vis:vis $marker:ident = $name:literal ($payload:ty);)+) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
            $vis struct $marker;

            impl $crate::Event for $marker {
                const NAME: &'static str = $name;
                type Payload = $payload;
            }
        )+
    };
}

#[cfg(test)]
mod tests {
    use crate::{Event, Method, NoParams};

    api_method! {
        /// A test method.
        Ping = "test.ping" (NoParams) -> u32;
        /// Another.
        pub(crate) Pong = "test.pong" (NoParams) -> String;
    }
    api_event! {
        /// A test event.
        Tick = "test.tick" (u64);
    }

    #[test]
    fn markers_carry_the_ts_names() {
        assert_eq!(Ping::NAME, "test.ping");
        assert_eq!(Pong::NAME, "test.pong");
        assert_eq!(Tick::NAME, "test.tick");
        let p: crate::EmptyParams = serde_json::from_str(r#"{"ignored": 1}"#).unwrap();
        assert_eq!(serde_json::to_string(&p).unwrap(), "{}");
        assert!(serde_json::from_str::<NoParams>(r#"{"x": 1}"#).is_err());
        assert!(serde_json::from_str::<NoParams>("null").is_err());
        assert_eq!(serde_json::to_string(&NoParams {}).unwrap(), "{}");
    }
}
