//! The operating system's random generator as a [`SecureRandomPort`] (TS `node:crypto`
//! `randomBytes`): OAuth PKCE verifiers, `state` values and askpass session tokens.

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::SecureRandomPort;

/// Bytes from the operating system's CSPRNG (`getrandom`).
#[derive(Debug, Clone, Copy, Default)]
pub struct OsRandom;

impl SecureRandomPort for OsRandom {
    fn bytes(&self, length: usize) -> Result<Vec<u8>> {
        let mut out = vec![0_u8; length];
        getrandom::fill(&mut out).map_err(|e| {
            AppError::new(
                ErrorCode::Io,
                Message::new(
                    "error.host.random",
                    "The system random number generator is unavailable.",
                ),
            )
            .with_cause_message(e.to_string())
        })?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_the_requested_number_of_bytes_and_they_differ() {
        let a = OsRandom.bytes(32).unwrap_or_default();
        let b = OsRandom.bytes(32).unwrap_or_default();
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(OsRandom.bytes(0).is_ok_and(|v| v.is_empty()));
    }
}
