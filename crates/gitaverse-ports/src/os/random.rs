//! Secure random port. Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/application/src/integrations/ports.ts` (OAuth `state` and PKCE verifiers).

use gitaverse_kernel::Result;

/// Cryptographically secure random bytes (`crypto.randomBytes` in the TypeScript host).
pub trait SecureRandomPort: Send + Sync {
    /// `length` random bytes.
    ///
    /// # Errors
    ///
    /// `Io` when the operating system's generator is unavailable. TypeScript throws there;
    /// Rust returns the error instead of panicking.
    fn bytes(&self, length: usize) -> Result<Vec<u8>>;
}
