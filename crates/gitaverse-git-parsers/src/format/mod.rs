//! `FormatSpec` and `git --version` parsing. Port of `src/format`.

mod format_spec;
mod git_version;

pub use format_spec::{
    FOR_EACH_REF_ATOMS, ForEachRefAtom, FormatCapabilities, FormatSpec, RecordFormat,
    RefEnrichName, RefRecordFormat,
};
pub use git_version::{GitVersion, parse_git_version};
