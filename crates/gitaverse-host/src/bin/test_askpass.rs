//! `gitaverse-host-test-askpass`: the askpass helper program for the host's own end-to-end
//! credential flows (feature `test-support`). It is `gitaverse-askpass` of
//! `gitaverse-git-remote` under another name: Cargo builds only a package's own binaries for its
//! integration tests (`CARGO_BIN_EXE_<name>`), and a production host ships `gitaverse-askpass`
//! next to its executable instead.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let env = |key: &str| std::env::var(key).ok();
    let mut stdout = std::io::stdout().lock();
    ExitCode::from(gitaverse_git_engine::remote::run_askpass_helper(
        args,
        &env,
        &mut stdout,
    ))
}
