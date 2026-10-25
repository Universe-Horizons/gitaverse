//! Status porcelain v2 and the operation-state reader. Port of `src/status`.

mod operation_state_reader;
mod status_v2_parser;

pub use operation_state_reader::{OperationStateFileSystem, OperationStateReader, StateFileKind};
pub use status_v2_parser::{StatusV2Options, StatusV2Parser, StatusV2Result};
