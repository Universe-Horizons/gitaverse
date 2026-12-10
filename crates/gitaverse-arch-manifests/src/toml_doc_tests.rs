use super::*;

const CARGO: &str = "[package]\nname = \"app\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\ncore.workspace = true\n\n[[bin]]\nname = \"app\"\npath = \"src/main.rs\"\n\n[[bin]]\nname = \"tool\"\n\n[target.'cfg(unix)'.dependencies]\nrustix = \"1\"\n\n[workspace]\nmembers = [\n  \"crates/*\",\n]\n";

#[test]
fn keys_have_their_lines_and_tables_their_extent() {
    let root = parse(CARGO).unwrap();
    let package = root.get("package").unwrap();
    assert_eq!((package.key_line, package.last), (1, 3));
    assert_eq!(package.get("name").unwrap().key_line, 2);
    assert_eq!(package.get_str("name"), Some("app"));
    let deps = root.get("dependencies").unwrap();
    let names: Vec<_> = deps.entries().iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["serde", "core"], "keys in the order of the file");
    assert_eq!(deps.get("serde").unwrap().key_line, 6);
    assert_eq!(
        deps.get("core")
            .unwrap()
            .get("workspace")
            .unwrap()
            .as_bool(),
        Some(true)
    );
}

#[test]
fn arrays_of_tables_and_dotted_headers() {
    let root = parse(CARGO).unwrap();
    let bins = root.get("bin").unwrap().items();
    assert_eq!(bins.len(), 2);
    assert_eq!((bins[0].key_line, bins[0].last), (9, 11));
    assert_eq!((bins[1].key_line, bins[1].last), (13, 14));
    let target = root.get("target").unwrap();
    let (cfg, table) = &target.entries()[0];
    assert_eq!(cfg, "cfg(unix)");
    assert_eq!(
        table
            .get("dependencies")
            .unwrap()
            .get("rustix")
            .unwrap()
            .key_line,
        17
    );
    let members = root.get("workspace").unwrap().get("members").unwrap();
    assert_eq!((members.key_line, members.last), (20, 22));
    assert_eq!(members.items()[0].as_str(), Some("crates/*"));
    assert_eq!(members.items()[0].key_line, 21);
}

#[test]
fn text_that_is_not_toml_gives_an_error_with_its_line() {
    assert_eq!(parse("a = 1\n[x\n").unwrap_err().line, 2);
    assert!(parse("a = 1\na = 2\n").is_err());
}
