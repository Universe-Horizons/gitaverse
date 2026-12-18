use super::*;

#[test]
fn commands_lose_their_leading_assignments() {
    assert_eq!(
        clean_command("node dist/server.js").as_deref(),
        Some("node dist/server.js")
    );
    assert_eq!(
        clean_command("NODE_ENV=placeholder-value  node   server.js").as_deref(),
        Some("node server.js")
    );
    assert_eq!(
        clean_command("cross-env A=1 B=\"placeholder-value x\" node x.js").as_deref(),
        Some("node x.js")
    );
    assert_eq!(clean_command("env A='p q' run").as_deref(), Some("run"));
    assert_eq!(clean_command("A=1").as_deref(), None);
    assert_eq!(clean_command("   ").as_deref(), None);
    assert_eq!(clean_command("env").as_deref(), Some("env"));
}

#[test]
fn environment_names() {
    assert!(is_env_name("DATABASE_URL"));
    assert!(is_env_name("_X1"));
    assert!(!is_env_name("1X"));
    assert!(!is_env_name("${X}"));
    assert!(!is_env_name(""));
}

#[test]
fn evidence_carries_lines_and_a_guarded_match() {
    let e = evidence(
        "a/Cargo.toml",
        (3, 5),
        "cargo.bin",
        "bin \"x\"",
        Confidence::Exact,
    );
    assert_eq!(e.lines.map(|l| (l.start, l.lines)), Some((3, 3)));
    assert_eq!(&*e.matched, "bin \"x\"");
    assert!(
        evidence("a", (0, 0), "d", "m", Confidence::Guess)
            .lines
            .is_none()
    );
}
