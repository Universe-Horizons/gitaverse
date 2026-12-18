//! Finds the programs the tool starts. A comment that names "ssh.exe" names nothing.

use std::path::PathBuf;

/// The file name of git on Windows.
pub const GIT_WINDOWS: &str = "git.exe";

/// Where the installer puts it.
pub const GIT_DEFAULT: &str = "C:\\Program Files\\Git\\cmd\\git.exe";

/// Words that look like a program and are none.
pub const NOT_PROGRAMS: [&str; 4] = ["git", "legit.exe", "git.exec", ".exe"];

/// The candidates under `dir`.
pub fn candidates(dir: &str) -> Vec<PathBuf> {
    // let other = "kubectl.exe";
    vec![PathBuf::from(dir).join(GIT_WINDOWS)]
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_client() {
        assert_eq!(super::candidates("bin").len(), 1);
        let _ = "psql.exe";
    }
}
