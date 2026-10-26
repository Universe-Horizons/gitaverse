//! Git ports: read and write ports, graph ports, query specifications and the engine record,
//! plus the remote, rewrite, blame and maintenance-extras ports consolidated in wave 2.

pub(crate) mod blame;
pub(crate) mod engine;
pub(crate) mod graph;
pub(crate) mod maintenance_extras;
pub(crate) mod queries;
pub(crate) mod read_ports;
pub(crate) mod remote;
pub(crate) mod rewrite;
pub(crate) mod write_ports;
