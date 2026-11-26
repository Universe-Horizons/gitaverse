//! What this binary was built from (Rust addition, F-148 "What's new"): the release notes for
//! people who use the app (`whats-new.md` in this crate) and the commit, embedded by `build.rs`.

use gitaverse_ui_model::{BuildInfo, ReleaseNotes, parse_release_notes};

/// `whats-new.md` as it was when this binary was built: the notes the "What's new" dialog shows.
pub const RELEASE_NOTES: &str = include_str!("../whats-new.md");

/// The commit it was built from (12 hex digits from git, or what a packager set in
/// `GITAVERSE_BUILD_COMMIT`); empty when unknown.
pub const COMMIT: &str = env!("GITAVERSE_BUILD_COMMIT");

/// The notes of [`RELEASE_NOTES`] for the system this binary runs on (a note marked
/// `platform: macos` shows only on macOS).
pub fn release_notes() -> ReleaseNotes {
    parse_release_notes(RELEASE_NOTES).for_os(std::env::consts::OS)
}

/// This build: its version, its commit and the id the "What's new" record keeps.
pub fn current() -> BuildInfo {
    BuildInfo::new(env!("CARGO_PKG_VERSION"), Some(COMMIT), RELEASE_NOTES)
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

    /// The guard that keeps the notes file in shape: `cargo xtask check` runs the workspace
    /// tests, so a note that breaks a rule (length, settings, developer terms, an icon the theme
    /// does not have) fails the gate.
    #[test]
    fn the_release_notes_are_built_in_and_pass_the_lint() {
        let problems = gitaverse_ui_model::lint_release_notes(RELEASE_NOTES);
        let report: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert!(problems.is_empty(), "whats-new.md:\n{}", report.join("\n"));
        let notes = parse_release_notes(RELEASE_NOTES);
        assert!(!notes.is_empty(), "whats-new.md has no notes");
        // The lint and the parser agree: every note written is a note read.
        let written = RELEASE_NOTES
            .lines()
            .filter(|l| l.starts_with("### "))
            .count();
        assert_eq!(notes.notes().count(), written);
        // This system's notes: every note without a platform, and only those of this system.
        let here = release_notes();
        assert!(here.notes().count() <= written);
        assert!(
            here.notes()
                .all(|n| n.platform.is_none_or(|p| p.key() == std::env::consts::OS))
        );
        for note in notes.notes() {
            let icon = note.icon.as_deref().unwrap_or(note.kind.default_icon());
            assert!(
                gitaverse_ui_theme::IconName::from_name(icon).is_some(),
                "{}: the theme has no icon \"{icon}\"",
                note.key
            );
        }
    }
}
