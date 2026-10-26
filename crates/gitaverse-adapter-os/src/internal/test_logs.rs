//! A `RecordingLogger` that is reliable when tests run in parallel.
//!
//! tracing-core computes a callsite's cached interest from the current thread's dispatcher
//! alone while only one dispatcher is registered (`has_just_one`). A callsite first reached on
//! a thread without the test's logger (another test, a pool thread) is then cached as `never`
//! for good, and the logging test misses its record. Two inert dispatchers that live for the
//! whole test binary keep tracing-core in its multi-dispatcher mode, where interest is the
//! union over every live dispatcher and is rebuilt whenever a logger is installed.

use std::sync::LazyLock;

use gitaverse_testing::RecordingLogger;
use tracing::Dispatch;
use tracing::subscriber::NoSubscriber;

static INERT: LazyLock<[Dispatch; 2]> = LazyLock::new(|| {
    [
        Dispatch::new(NoSubscriber::default()),
        Dispatch::new(NoSubscriber::default()),
    ]
});

/// A recording logger (every level) usable from parallel tests.
pub(crate) fn logger() -> RecordingLogger {
    LazyLock::force(&INERT);
    let logger = RecordingLogger::new();
    tracing::callsite::rebuild_interest_cache();
    logger
}
