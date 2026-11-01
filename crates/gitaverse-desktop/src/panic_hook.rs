//! The panic hook (Rust addition, ADR-0007): a panic's message goes through the kernel's
//! `redact` before it reaches the terminal, so a registered secret (the Anthropic API key, a
//! credential) or credentials in a URL never appear in a crash report.

use std::io::Write as _;
use std::panic::PanicHookInfo;

use gitaverse_kernel::redact;

/// The line printed for a panic with `message` at `location`, redacted.
pub fn panic_line(message: &str, location: Option<(&str, u32)>) -> String {
    let at = location.map_or_else(String::new, |(file, line)| format!(" at {file}:{line}"));
    format!("gitaverse panicked{at}: {}", redact(message))
}

fn message_of(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".to_owned())
}

/// Replaces the default panic hook with one that redacts the message.
pub fn install_redacting_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let line = panic_line(
            &message_of(info),
            info.location().map(|l| (l.file(), l.line())),
        );
        let _ = writeln!(std::io::stderr(), "{line}");
    }));
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::Secret;

    use super::panic_line;

    #[test]
    fn a_registered_key_never_appears_in_a_panic_line() {
        let key = Secret::new("sk-ant-sentinel-panic-0000000000000000");
        let line = panic_line(
            &format!("bad state while sending {}", key.expose()),
            Some(("src/x.rs", 7)),
        );
        assert!(!line.contains(key.expose()), "{line}");
        assert!(line.starts_with("gitaverse panicked at src/x.rs:7: bad state while sending "));
        let url = panic_line("GET https://user:hunter2@example.test/x", None);
        assert!(!url.contains("hunter2"), "{url}");
    }
}
