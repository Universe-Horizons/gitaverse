//! The old configuration format.

/// Where the old configuration lived.
pub struct LegacyConfig {
    /// Its file.
    pub path: String,
}

impl LegacyConfig {
    /// Reads it.
    pub fn load() -> Self {
        Self {
            path: String::from("config.ini"),
        }
    }
}

/// Whether a file is in the old format.
pub fn is_legacy(name: &str) -> bool {
    name.ends_with(".ini")
}
