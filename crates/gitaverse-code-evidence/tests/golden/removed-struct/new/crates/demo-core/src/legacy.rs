//! The old configuration format.

/// Whether a file is in the old format.
pub fn is_legacy(name: &str) -> bool {
    name.ends_with(".ini")
}
