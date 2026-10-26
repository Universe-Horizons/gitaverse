//! Helpers shared by the real-git suites of this crate.

#![allow(
    dead_code,
    unreachable_pub,
    reason = "each test binary uses a different subset of these helpers"
)]

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use gitaverse_git_fixtures::{GitCallOptions, Repo};

/// `Buffer.from(stdout).toString('utf8').trimEnd()` of `repo.git(args)`.
pub fn out(repo: &Repo, args: &[&str]) -> String {
    let r = repo.git(args).unwrap();
    String::from_utf8_lossy(&r.stdout).trim_end().to_owned()
}

/// [`out`] in another working directory.
pub fn out_in(repo: &Repo, args: &[&str], cwd: &Path) -> String {
    let r = repo.git_with(args, &GitCallOptions::cwd(cwd)).unwrap();
    String::from_utf8_lossy(&r.stdout).trim_end().to_owned()
}

/// Whether `path` exists (without following a final symbolic link).
pub fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Set in the environment of a test re-run by [`run_child`].
pub const CHILD_MARKER: &str = "GITAVERSE_FIXTURES_CHILD";

/// True inside a test re-run by [`run_child`]. The child half of such a test returns at once
/// when this is false, so it is a no-op in the normal run.
pub fn in_child() -> bool {
    std::env::var_os(CHILD_MARKER).is_some()
}

/// Re-runs the test `name` of the current test binary in a child process with `set` added to
/// and `remove` removed from the environment, and asserts that it passes. This is how tests
/// change process environment variables (`HOME`, `TMPDIR`, `GIT_*`, `GITAVERSE_TEST_*`) without
/// `std::env::set_var`, which is `unsafe` and would race with the other test threads.
pub fn run_child(name: &str, set: &[(&str, &OsStr)], remove: &[&str]) {
    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    cmd.args([
        name,
        "--exact",
        "--include-ignored",
        "--nocapture",
        "--test-threads=1",
    ])
    .env(CHILD_MARKER, "1");
    for key in remove {
        cmd.env_remove(key);
    }
    for (key, value) in set {
        cmd.env(key, value);
    }
    let output = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "child test {name} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("1 passed"),
        "child test {name} did not run:\n{stdout}"
    );
}
