//! The rewrite services (port of `rewrite/services/`).

pub(crate) mod conflict_prevention;
pub(crate) mod conflicts;
pub(crate) mod facade;
pub(crate) mod gitflow;
pub(crate) mod merge;
pub(crate) mod notify;
pub(crate) mod operation_state;
pub(crate) mod rebase;
pub(crate) mod undo;
