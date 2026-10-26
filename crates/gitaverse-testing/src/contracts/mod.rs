//! Contract suites (ADR-0003 layer C) shared by several implementations of a port that the
//! wave 2 port consolidation moved into `gitaverse-ports` (rust-port-plan.md §3).
//!
//! TypeScript keeps one copy of each suite per implementing package (the hosting adapters
//! vendor `hosting-provider.contract.ts`, waiting for `@gitaverse/ports/contracts`). In Rust a
//! suite asserts, so it lives in this test crate instead of the ports crate, once.
//!
//! Each suite is a module of `pub async fn` cases named after the TypeScript `it(...)`
//! descriptions in snake case, a `CASES` list, and a binding macro that expands to one
//! `#[test]` per case in the caller's crate, so failures are reported per case:
//!
//! ```text
//! gitaverse_testing::credential_store_contract!(in_memory, async || {
//!     std::sync::Arc::new(InMemorySessionStore::new()) as std::sync::Arc<dyn CredentialStorePort>
//! });
//! ```
//!
//! Engine-only suites (read, write, remote, rewrite, blame) stay with the engine crate's tests,
//! as in TypeScript.
//!
//! `read_engine_smoke` (from `packages/testing/src/read-model/read-engine-smoke.contract.ts`) is
//! a scenario-based suite on the [`contract`](crate::contract) harness: its cases take a
//! [`ContractMake`](crate::contract::ContractMake) and build subjects per scenario. It is bound
//! here to `InMemoryReadModel` built by `ScenarioBuilder`, and in this crate's integration tests
//! to the model built from a snapshot of the real `basic` repository.

pub mod credential_store;
pub mod hosting_provider;
pub mod read_engine_smoke;

#[cfg(test)]
mod tests;
