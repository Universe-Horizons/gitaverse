//! Test-only real OS ports for the engine crates' real-git tests: a [`RealProcessSpawner`],
//! [`RealFileSystem`], [`RealClock`] and [`RealEnv`].
//!
//! Port of `git-cli-engine/src/{read,write}/__fixtures__/real-{os,spawner}.ts`, starting from
//! `gitaverse-git-exec`'s `tests/common`. The production adapters are `gitaverse-adapter-os`
//! (wave 3), which engine tests may not depend on; these mirror their contracts closely enough
//! for git:
//!
//! - **Spawner:** no shell, exactly the given environment, the executable resolved on the
//!   child's own `PATH`, a process group per child on POSIX, `kill(Tree)` reaching
//!   grandchildren (`SIGTERM`, then `SIGKILL` after 500 ms) and `taskkill /T /F` on Windows,
//!   cancellation through [`CallOptions::cancel`](gitaverse_kernel::CallOptions) and the
//!   timeout through [`CallOptions::timeout`](gitaverse_kernel::CallOptions) (measured on the
//!   spawner's [`RealClock`]).
//! - **File system:** every [`FileSystemPort`](gitaverse_ports::FileSystemPort) method over
//!   `std::fs` (`NotFound` and `NotADirectory` map to `ErrorCode::NotFound`, the rest to
//!   `ErrorCode::Io`, with the path in the details).
//! - **Clock:** wall clock (`now`, never decreasing), monotonic clock and timers on one
//!   background thread.
//! - **Env:** an [`EnvPort`](gitaverse_ports::EnvPort) over a fixed variable map (the
//!   isolated environment's), case-insensitive on Windows.
//!
//! The futures are ready at once (blocking `std::fs` calls inside): fine for tests, not for
//! production code.

mod clock;
mod env;
mod fs;
mod spawner;

pub use clock::RealClock;
pub use env::RealEnv;
pub use fs::RealFileSystem;
pub use spawner::{RealProcessSpawner, is_alive};
