//! Fake process spawners (port of `process/`): [`FakeProcessSpawner`] plays scripted output per
//! argv pattern, [`ControllableProcessSpawner`] hands every process to the test.

mod argv;
mod child;
mod controllable;
mod fake;

pub use argv::{
    ArgvMatcher, ArgvMatcherSpec, ArgvToken, args_match, describe_matcher, describe_spec,
    matches_spec,
};
pub use child::kill_signal;
pub use controllable::{ControllableProcess, ControllableProcessSpawner};
pub use fake::{FakeProcessSpawner, RecordedSpawn, ScriptedResponse};

#[cfg(test)]
mod tests;
