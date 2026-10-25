//! Reusable contract suites for port implementations (TypeScript `@gitaverse/ports/contracts`).
//!
//! Reserved, as in TypeScript, where `src/contracts/index.ts` is empty: the suites are authored
//! by the modules that implement the ports. In Rust each suite is a generic function over a
//! factory, for example `fn refs_contract(factory: impl Fn() -> Arc<dyn RefsPort>)`, run against
//! the real adapter, the fakes and the composite engine (coding standards §10, layer C). They
//! arrive with the wave 2 port consolidation (rust-port-plan.md §3) and the engine and adapter
//! ports; nothing is declared here yet.
