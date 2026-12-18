//! `gitaverse [--smoke-test] [--dump-a11y <file>] [<folder>...]`: the Gitaverse desktop app
//! (see the `gitaverse_desktop` library).
//!
//! It is also git's askpass helper (TS ran `process.execPath` with its helper script): the
//! core runs this executable with `--gitaverse-askpass-helper` before a git or ssh prompt, and
//! that mode relays the prompt to the window and prints the answer, nothing else.
//!
//! Before the window starts, the binary may run itself once more with a narrowed GPU driver
//! set (`gitaverse_desktop::gpu_env`; `GITAVERSE_NO_REEXEC=1` turns that off).

use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    // Panic messages are redacted before they reach the terminal (ADR-0007).
    gitaverse_desktop::panic_hook::install_redacting_panic_hook();
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let env = |key: &str| std::env::var(key).ok();
    if let Some(code) =
        gitaverse_host::run_askpass_helper_mode(args, &env, &mut std::io::stdout().lock())
    {
        return ExitCode::from(code);
    }
    // Only the GPUs' own Vulkan drivers and no EGL vendor (ADR-0006, notes on decision 6);
    // returns when there is nothing to narrow.
    #[cfg(unix)]
    gitaverse_desktop::gpu_env::relaunch_narrowed();
    let options = gitaverse_desktop::LaunchOptions::parse(
        std::env::args_os()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned()),
    )
    .with_memory_env(&env)
    .with_session_env(&env)
    .with_motion_env(&env);
    let outcome = gitaverse_desktop::run(&options);
    #[cfg(unix)]
    if outcome.window_failed {
        // The narrowed drivers could not render the window: once more with the user's own.
        gitaverse_desktop::gpu_env::relaunch_fallback(&env);
    }
    let code = outcome.code;
    if options.smoke_test {
        let verdict = if code == ExitCode::SUCCESS {
            "passed: the first frame was drawn"
        } else {
            "failed: no frame was drawn"
        };
        // The report of the smoke run is the binary's only console output.
        let _ = writeln!(std::io::stdout(), "gitaverse --smoke-test {verdict}");
    }
    if let Some(path) = &options.dump_a11y {
        let verdict = if code == ExitCode::SUCCESS {
            format!("wrote the accessibility tree to {}", path.display())
        } else {
            "failed: accessibility was not activated or the tree could not be written".to_owned()
        };
        let _ = writeln!(std::io::stdout(), "gitaverse --dump-a11y {verdict}");
    }
    code
}
