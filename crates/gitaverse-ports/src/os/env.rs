//! Process environment port: replaces `std::env`, OS queries and platform checks in the core.
//! Port of `packages/ports/src/os/env.ts`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Supported operating systems (named as Node's `process.platform`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Platform {
    /// Linux.
    Linux,
    /// Windows.
    Win32,
    /// macOS.
    Darwin,
}

impl Platform {
    /// The separator of `PATH`-like lists on this platform.
    pub fn path_separator(self) -> PathSeparator {
        match self {
            Self::Win32 => PathSeparator::Semicolon,
            Self::Linux | Self::Darwin => PathSeparator::Colon,
        }
    }
}

/// Separator of `PATH`-like lists: TypeScript's `':' | ';'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathSeparator {
    /// `:` (POSIX).
    Colon,
    /// `;` (Windows).
    Semicolon,
}

impl PathSeparator {
    /// The separator character.
    pub fn as_char(self) -> char {
        match self {
            Self::Colon => ':',
            Self::Semicolon => ';',
        }
    }
}

/// Read-only facts about the host process and its environment.
pub trait EnvPort: Send + Sync {
    /// The operating system.
    fn platform(&self) -> Platform;
    /// Logical CPUs available (at least 1).
    fn cpu_count(&self) -> usize;
    /// One environment variable; case-insensitive on Windows.
    fn get(&self, name: &str) -> Option<String>;
    /// The user's home directory.
    fn home_dir(&self) -> &Path;
    /// Per-user application data directory of this app (e.g. `~/.config/gitaverse`).
    fn app_data_dir(&self) -> &Path;
    /// The temporary directory.
    fn tmp_dir(&self) -> &Path;
    /// Separator of `PATH`-like lists.
    fn path_separator(&self) -> PathSeparator;
    /// The environment the host was started with (variables that are not valid Unicode
    /// removed); the base from which child process environments are built.
    fn inherited(&self) -> &BTreeMap<String, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_use_the_node_names_and_their_path_separator() {
        let names: Vec<_> = [Platform::Linux, Platform::Win32, Platform::Darwin]
            .iter()
            .map(|p| serde_json::to_value(p).unwrap())
            .collect();
        assert_eq!(names, ["linux", "win32", "darwin"]);
        assert_eq!(Platform::Win32.path_separator().as_char(), ';');
        assert_eq!(Platform::Linux.path_separator().as_char(), ':');
        assert_eq!(Platform::Darwin.path_separator(), PathSeparator::Colon);
    }
}
