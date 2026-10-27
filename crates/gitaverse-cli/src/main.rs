//! The `gitaverse-core` binary (port of `packages/host-node/src/bin.ts`): runs
//! [`gitaverse_cli::run_cli`] on the process arguments and streams, on a `smol` executor, and
//! turns SIGINT / SIGTERM into a cancellation, so child git processes are killed and sinks
//! flushed before the process ends. A second signal ends the process at once (exit 130).
//!
//! It is also its own askpass helper (TS ran `process.execPath` with its helper script): the
//! core's askpass bridge runs this executable with `--gitaverse-askpass-helper` before git's
//! or ssh's prompt, and that mode relays the prompt and prints the answer, nothing else.

use std::process::ExitCode;

use gitaverse_cli::{CliIo, EXIT_CANCELLED, RunCliOptions, Runtime, run_cli};
use gitaverse_kernel::CancellationToken;
use smol::stream::StreamExt as _;

/// Cancels `cancel` on the first SIGINT or SIGTERM (Ctrl-C on Windows); a second one exits.
fn watch_signals(runtime: &Runtime, cancel: &CancellationToken) {
    #[cfg(unix)]
    let wanted = [async_signal::Signal::Int, async_signal::Signal::Term];
    #[cfg(not(unix))]
    let wanted = [async_signal::Signal::Int];
    // Without signal handling the process still works; it just ends at once on Ctrl-C.
    let Ok(mut signals) = async_signal::Signals::new(wanted) else {
        return;
    };
    let cancel = cancel.clone();
    (runtime.spawner())(Box::pin(async move {
        let mut seen = 0;
        while signals.next().await.is_some() {
            seen += 1;
            if seen > 1 {
                #[expect(
                    clippy::exit,
                    reason = "a second signal is the user insisting: end now, as Node does"
                )]
                std::process::exit(i32::from(EXIT_CANCELLED));
            }
            cancel.cancel();
        }
    }));
}

fn main() -> ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let env = |key: &str| std::env::var(key).ok();
    if let Some(code) =
        gitaverse_host::run_askpass_helper_mode(args, &env, &mut std::io::stdout().lock())
    {
        return ExitCode::from(code);
    }
    let runtime = Runtime::new(Runtime::default_helpers());
    let cancel = CancellationToken::new();
    watch_signals(&runtime, &cancel);
    let mut options = RunCliOptions::new(runtime.spawner());
    options.cancel = Some(cancel);
    // Without its own path the core falls back to a `gitaverse-askpass` next to the binary.
    options.askpass_helper = std::env::current_exe().ok();
    let io = CliIo::process();
    let code = runtime.block_on(run_cli(std::env::args_os().skip(1), &io, options));
    ExitCode::from(code)
}
