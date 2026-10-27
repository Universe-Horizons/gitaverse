//! The plain `CallOptions` of a call, with a default priority. Port of
//! `workspaces/internal/call.ts` (TS copied the four `CallOptions` fields out of a richer options
//! object; Rust options keep their `CallOptions` apart, so only the priority default remains).

use gitaverse_kernel::{CallOptions, Priority};

/// A copy of `o` (same cancellation token, timeout and correlation id) whose priority falls
/// back to `default_priority`.
pub(crate) fn call_of(o: &CallOptions, default_priority: Option<Priority>) -> CallOptions {
    let mut call = o.clone();
    if call.priority.is_none() {
        call.priority = default_priority;
    }
    call
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_token_and_defaults_the_priority() {
        let o = CallOptions::default();
        let c = call_of(&o, Some(Priority::Background));
        assert_eq!(c.priority, Some(Priority::Background));
        o.cancel.cancel();
        assert!(c.cancel.is_cancelled());
        let mine = CallOptions {
            priority: Some(Priority::Interactive),
            ..CallOptions::default()
        };
        assert_eq!(
            call_of(&mine, Some(Priority::Background)).priority,
            Some(Priority::Interactive)
        );
    }
}
