use super::*;

#[test]
fn values_are_removed_and_the_line_count_kept() {
    let text = "# comment\nA=placeholder-value\nexport B=\"placeholder-value\"\n  C = 'placeholder-value'\n\nD=\n";
    assert_eq!(env_names_only(text), "\nA=\nB=\nC=\n\nD=\n");
}

#[test]
fn a_quoted_value_over_several_lines_never_leaks() {
    let text =
        "KEY=\"placeholder-value\nLOOKS_LIKE=placeholder-value\nend\"\nNEXT=placeholder-value";
    assert_eq!(env_names_only(text), "KEY=\n\n\nNEXT=");
    let single = "KEY='a\nB=c'\nC=d";
    assert_eq!(env_names_only(single), "KEY=\n\nC=");
    let escaped = "KEY=\"a \\\" still open\nB=c\"\nC=d";
    assert_eq!(env_names_only(escaped), "KEY=\n\nC=");
}

#[test]
fn anything_that_is_not_an_assignment_becomes_empty() {
    let text = "not an assignment\nexport\nexportX=1\n1A=2\nA-B=3\n=4\nA: 5\r\nB=6\r\n";
    assert_eq!(env_names_only(text), "\n\nexportX=\n\n\n\n\nB=\n");
}

#[test]
fn the_variant_comes_from_the_file_name() {
    for (path, v) in [
        (".env", None),
        (".env.example", None),
        (".env.sample", None),
        ("svc/.env.template", None),
        (".env.staging.example", Some("staging")),
        (".env.production", Some("production")),
        (".env.Production.local", Some("production")),
        (".env.local", Some("local")),
    ] {
        assert_eq!(variant(path).as_deref(), v, "{path}");
    }
}
