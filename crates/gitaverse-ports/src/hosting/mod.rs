//! Hosting ports (implementation-plan.md M-33): `HostingProviderPort` and its records, and the
//! `ProviderFactory` plug-in shape.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/application/src/integrations/ports.ts`. Each TypeScript hosting adapter
//! (`adapter-hosting-*`) carries a verbatim copy of that file; in Rust they all use these
//! traits.
//!
//! Error conventions every provider follows (pinned by the hosting provider contract suite):
//!
//! - `AuthFailed`: 401, or 403 without a rate-limit signal (bad, expired or under-scoped token).
//! - `NotFound`: unknown repository, pull request, issue or user (also 404 for private data).
//! - `InvalidArgument`: input the provider refused (422 validation errors).
//! - `PreconditionFailed`: the provider refused the state change (`reason`: `notMergeable`,
//!   `headChanged`, `alreadyExists`, `draft`, ...).
//! - `Io` with `retryable: true`: network failures and 5xx; rate limits add
//!   `details.reason = "rateLimited"` and `details.retryAfterMs` (from `Retry-After` or the
//!   reset header).
//! - `Timeout` / `Cancelled`: the call's deadline elapsed / its token was cancelled.
//! - `Unsupported`: the provider has no such feature (`details.feature`).
//!
//! Tokens never appear in records, errors or logs.

pub(crate) mod provider;
pub(crate) mod records;
