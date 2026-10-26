//! `cargo xtask <task>`: see the `gitaverse_xtask` library for the tasks.

use std::process::ExitCode;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    ExitCode::from(gitaverse_xtask::run(
        argv,
        &gitaverse_xtask::repo_root(),
        &mut stdout,
        &mut stderr,
    ))
}
