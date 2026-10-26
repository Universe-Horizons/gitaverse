//! The remote contract suite (port of `remote/contracts/remote.contract.ts`): a module of
//! `pub async fn` cases over a `ContractMake` of its subject type, plus a binding macro that
//! expands to one `#[test]` per case, so any implementation of `RemotePort` can be bound with
//! one line (see `remote_contract_int.rs`). It depends only on the ports, the
//! `gitaverse-testing` harness and the fixture repositories.

#![allow(
    unreachable_pub,
    reason = "suite cases are public to the binding macro of this test crate"
)]

#[macro_use]
pub mod remote;
