//! What this binary was built from (Rust addition, F-148 "What's new"): the changelog and the
//! commit, embedded by `build.rs`.

use gitaverse_ui_model::BuildInfo;

/// `CHANGELOG.md` as it was when this binary was built (empty when the build had none).
pub const CHANGELOG: &str = include_str!(env!("GITAVERSE_CHANGELOG"));

/// The commit it was built from (12 hex digits from git, or what a packager set in
/// `GITAVERSE_BUILD_COMMIT`); empty when unknown.
pub const COMMIT: &str = env!("GITAVERSE_BUILD_COMMIT");

/// This build: its version, its commit and the id the "What's new" record keeps.
pub fn current() -> BuildInfo {
    BuildInfo::new(env!("CARGO_PKG_VERSION"), Some(COMMIT), CHANGELOG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_id_starts_with_the_version_and_the_commit_is_hex_or_empty() {
        let build = current();
        assert!(
            build
                .id
                .starts_with(&format!("{}+", env!("CARGO_PKG_VERSION")))
        );
        assert!(
            COMMIT.is_empty() || COMMIT.bytes().all(|b| b.is_ascii_hexdigit()),
            "{COMMIT}"
        );
        assert_eq!(build.commit.is_some(), !COMMIT.is_empty());
    }

    #[test]
    fn the_changelog_is_built_in_and_reads_as_release_notes() {
        let notes = gitaverse_ui_model::parse_changelog(CHANGELOG);
        assert_ne!(notes.releases.len(), 0);
    }
}
