//! Opens the platform's terminal in a folder (TS `electron/main.ts` `openTerminal`).
//!
//! The candidates are tried in order; the first one that starts wins, as in TS, where a spawn
//! `error` event tried the next one and a `spawn` event resolved `true`.

use std::path::Path;
use std::process::{Child, Command, Stdio};

/// A program to try, with its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
}

impl Candidate {
    pub(crate) fn new(program: &str, args: &[&str]) -> Self {
        Self {
            program: program.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        }
    }
}

/// The platform of the terminal candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Platform {
    MacOs,
    Windows,
    /// Linux and the other Unix desktops.
    Unix,
}

impl Platform {
    /// The platform this binary runs on.
    pub(crate) fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }
}

/// The terminals to try in `cwd` (TS `candidates`): Terminal.app on macOS, a new `cmd.exe` on
/// Windows, and on Linux `$TERMINAL` then the common emulators.
pub(crate) fn candidates(
    platform: Platform,
    cwd: &str,
    terminal_env: Option<&str>,
) -> Vec<Candidate> {
    match platform {
        Platform::MacOs => vec![Candidate::new("open", &["-a", "Terminal", cwd])],
        Platform::Windows => vec![Candidate::new("cmd.exe", &["/c", "start", "cmd.exe"])],
        Platform::Unix => terminal_env
            .filter(|t| !t.is_empty())
            .map(|t| Candidate::new(t, &[]))
            .into_iter()
            .chain(
                [
                    "x-terminal-emulator",
                    "gnome-terminal",
                    "konsole",
                    "xfce4-terminal",
                    "xterm",
                ]
                .into_iter()
                .map(|p| Candidate::new(p, &[])),
            )
            .collect(),
    }
}

/// Starts the first candidate that starts, detached from the app's terminal and in its own
/// process group (TS `detached: true, stdio: 'ignore'`); `None` when none could start.
pub(crate) fn launch(candidates: &[Candidate], cwd: &Path) -> Option<(Child, String)> {
    candidates.iter().find_map(|c| {
        let mut command = Command::new(&c.program);
        command
            .args(&c.args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The user's driver set and allocator settings, not the window's (crate::gpu_env).
        for key in crate::gpu_env::relaunch_only_env(|k| std::env::var(k).ok()) {
            command.env_remove(key);
        }
        // The Anthropic credentials stay with the app (ADR-0007).
        for key in gitaverse_kernel::env::SCRUBBED_VARS {
            command.env_remove(key);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.process_group(0);
        }
        match command.spawn() {
            Ok(child) => Some((child, c.program.clone())),
            Err(e) => {
                tracing::debug!(program = %c.program, kind = ?e.kind(), "desktop.terminal.notStarted");
                None
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_platform_has_its_terminals() {
        assert_eq!(
            candidates(Platform::MacOs, "/r", None),
            [Candidate::new("open", &["-a", "Terminal", "/r"])]
        );
        assert_eq!(
            candidates(Platform::Windows, "C:\\r", None),
            [Candidate::new("cmd.exe", &["/c", "start", "cmd.exe"])]
        );
        let unix: Vec<String> = candidates(Platform::Unix, "/r", Some("alacritty"))
            .into_iter()
            .map(|c| c.program)
            .collect();
        assert_eq!(
            unix,
            [
                "alacritty",
                "x-terminal-emulator",
                "gnome-terminal",
                "konsole",
                "xfce4-terminal",
                "xterm"
            ]
        );
        // An empty or unset $TERMINAL is skipped.
        assert_eq!(candidates(Platform::Unix, "/r", Some("")).len(), 5);
        assert_eq!(candidates(Platform::Unix, "/r", None).len(), 5);
    }

    #[cfg(unix)]
    #[test]
    fn the_first_program_that_starts_wins() {
        let dir = std::env::temp_dir();
        let tried = [
            Candidate::new("/nonexistent/gitaverse-no-terminal", &[]),
            Candidate::new("true", &[]),
        ];
        let (mut child, program) = launch(&tried, &dir).expect("`true` starts");
        assert_eq!(program, "true");
        assert!(child.wait().expect("waits").success());
        assert!(launch(&tried[..1], &dir).is_none());
        assert!(launch(&[], &dir).is_none());
    }
}
