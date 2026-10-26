//! The write contract suites (port of `write/contracts/*.contract.ts`). Each suite is a module
//! of `pub async fn` cases over a `ContractMake` of its subject type, plus a binding macro
//! that expands to one `#[test]` per case, so any implementation of the port can be bound with
//! one line (see `write_engine_contract_int.rs`). They depend only on the ports, the
//! `gitaverse-testing` harness and the fixture repositories.

#![allow(
    unreachable_pub,
    reason = "suite cases are public to the binding macros of this test crate"
)]

#[macro_use]
pub mod branch;
#[macro_use]
pub mod commit;
#[macro_use]
pub mod hooks_maintenance;
#[macro_use]
pub mod ref_update;
#[macro_use]
pub mod reset_revert;
#[macro_use]
pub mod stash;
#[macro_use]
pub mod submodule;
#[macro_use]
pub mod tag;
#[macro_use]
pub mod working_tree;
#[macro_use]
pub mod worktree;
