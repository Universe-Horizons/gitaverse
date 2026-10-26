//! `gitaverse-askpass`: the askpass helper program git and ssh run for credential prompts. It
//! relays the prompt to the Gitaverse process that started the askpass session and prints the
//! answer (see `gitaverse_git_remote::run_askpass_helper`).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let env = |key: &str| std::env::var(key).ok();
    let mut stdout = std::io::stdout().lock();
    ExitCode::from(gitaverse_git_remote::run_askpass_helper(
        args,
        &env,
        &mut stdout,
    ))
}
