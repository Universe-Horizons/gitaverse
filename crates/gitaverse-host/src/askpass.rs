//! Askpass helper mode of a host executable (Rust addition): TS ran its helper script with
//! Node (`process.execPath` plus `askpass.cjs`); a Rust host runs its own executable with
//! [`ASKPASS_HELPER_ARG`] before the prompt, so it needs no second program next to it. The
//! executable's `main` calls [`run_askpass_helper_mode`] first and, when it answers, exits
//! with that code; the core is told to use the executable through
//! [`CoreOptions::askpass_helper`](crate::CoreOptions::askpass_helper) and
//! [`CoreOptions::askpass_helper_args`](crate::CoreOptions::askpass_helper_args).

use std::io::Write;

use gitaverse_git_engine::remote::run_askpass_helper;

/// The first argument that puts a host executable in askpass helper mode. It is not a valid
/// command of any host, so it cannot collide with a normal invocation.
pub const ASKPASS_HELPER_ARG: &str = "--gitaverse-askpass-helper";

/// The arguments the askpass bridge places before the prompt when it runs a host executable
/// in helper mode.
pub fn askpass_helper_args() -> Vec<String> {
    vec![ASKPASS_HELPER_ARG.to_owned()]
}

/// Runs the askpass helper when `args` (the process arguments after the program name) start
/// with [`ASKPASS_HELPER_ARG`]: the rest is the prompt, `env` reads the session's address and
/// token, the answer goes to `out`. Returns the helper's exit code, or `None` when `args` do
/// not select helper mode (the host then runs normally).
pub fn run_askpass_helper_mode<I>(
    args: I,
    env: &dyn Fn(&str) -> Option<String>,
    out: &mut dyn Write,
) -> Option<u8>
where
    I: IntoIterator<Item = String>,
{
    let mut args = args.into_iter();
    let first = args.next()?;
    (first == ASKPASS_HELPER_ARG).then(|| run_askpass_helper(args, env, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn other_arguments_do_not_select_helper_mode() {
        let mut out = Vec::new();
        assert_eq!(
            run_askpass_helper_mode(Vec::new(), &|_| None, &mut out),
            None
        );
        let normal = strings(&["open", ".", "graph"]);
        assert_eq!(run_askpass_helper_mode(normal, &|_| None, &mut out), None);
        // Only the first argument counts.
        let later = strings(&["doctor", ASKPASS_HELPER_ARG]);
        assert_eq!(run_askpass_helper_mode(later, &|_| None, &mut out), None);
        assert_eq!(out, b"");
    }

    #[test]
    fn helper_mode_without_a_session_fails_closed() {
        let mut out = Vec::new();
        let args = strings(&[ASKPASS_HELPER_ARG, "Password for 'https://x':"]);
        assert_eq!(run_askpass_helper_mode(args, &|_| None, &mut out), Some(1));
        assert_eq!(out, b"");
    }

    #[test]
    fn the_bridge_is_given_the_helper_argument() {
        assert_eq!(askpass_helper_args(), [ASKPASS_HELPER_ARG]);
    }
}
