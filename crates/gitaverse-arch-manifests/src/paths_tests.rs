use super::*;

#[test]
fn directories_and_file_names() {
    assert_eq!(dir_of("Cargo.toml"), "");
    assert_eq!(dir_of("crates/a/Cargo.toml"), "crates/a");
    assert_eq!(file_name("crates/a/Cargo.toml"), "Cargo.toml");
    assert_eq!(file_name("Procfile"), "Procfile");
}

#[test]
fn joins_are_normalised_and_stay_in_the_repository() {
    assert_eq!(join("", "./services/api").as_deref(), Some("services/api"));
    assert_eq!(join("crates/a", "../b").as_deref(), Some("crates/b"));
    assert_eq!(join("crates/a", ".").as_deref(), Some("crates/a"));
    assert_eq!(join("", ".").as_deref(), Some(""));
    assert_eq!(join("a", "b\\c/").as_deref(), Some("a/b/c"));
    assert_eq!(join("", "../outside"), None);
    assert_eq!(join("a", "/etc"), None);
    assert_eq!(join("a", "C:/x"), None);
}

#[test]
fn relative_paths_under_a_base() {
    assert_eq!(relative_to("a/b/c", "a"), Some("b/c"));
    assert_eq!(relative_to("a", "a"), Some(""));
    assert_eq!(relative_to("ab/c", "a"), None);
    assert_eq!(relative_to("x", ""), Some("x"));
}

#[test]
fn workspace_globs_match_by_segment() {
    assert!(glob_match("crates/*", "crates/kernel"));
    assert!(!glob_match("crates/*", "crates/kernel/sub"));
    assert!(glob_match("./packages/*/", "packages/ui"));
    assert!(glob_match("crates/gitaverse-*", "crates/gitaverse-kernel"));
    assert!(!glob_match("crates/gitaverse-*", "crates/other"));
    assert!(glob_match("apps/**", "apps/web/site"));
    assert!(glob_match("apps/**", "apps"));
    assert!(glob_match("**/tests/**", "a/b/tests/c"));
    assert!(glob_match("svc/a?i", "svc/api"));
    assert!(glob_match("tools/xtask", "tools/xtask"));
    assert!(!glob_match("tools/xtask", "tools"));
    assert!(glob_match("*", "a"));
    assert!(!glob_match("*", ""));
}
