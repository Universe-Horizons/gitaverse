//! The root items of `local-stack.ts`: [`real_clock`], [`visible_state`] and [`RepoBuilder`].
//! `open_local_stack` and `LocalStack` need the command pipeline and the local handlers, so
//! they live in the `local` module (feature `local`) and are re-exported at the root from
//! there.

use std::sync::OnceLock;

use gitaverse_adapter_os::SystemClock;
use gitaverse_git_fixtures::{ObservableState, Repo, RepoFixtureBuilder};
use gitaverse_kernel::Result;

/// Wall-clock `ClockPort` for real repositories (TS `realClock`): one process-wide
/// `SystemClock` (its timer thread lives as long as the process); clones share it.
pub fn real_clock() -> SystemClock {
    static CLOCK: OnceLock<SystemClock> = OnceLock::new();
    CLOCK.get_or_init(SystemClock::new).clone()
}

/// Drops `refs/gitaverse/*` (the undo chain moves with every snapshot; TS `visibleState`).
pub fn visible_state(mut s: ObservableState) -> ObservableState {
    s.refs.retain(|k, _| !k.starts_with("refs/gitaverse/"));
    s
}

/// Anything that builds a fixture repository (TS `RepoBuilder`; a `RepoFixtureBuilder` fits,
/// and so does a closure through [`RepoSource`](crate::RepoSource)).
pub trait RepoBuilder {
    /// Builds the repository.
    ///
    /// # Errors
    ///
    /// The fixture's error (a git failure, an invalid recipe).
    fn build_repo(self) -> Result<Repo>;
}

impl RepoBuilder for RepoFixtureBuilder {
    fn build_repo(self) -> Result<Repo> {
        self.build()
    }
}
