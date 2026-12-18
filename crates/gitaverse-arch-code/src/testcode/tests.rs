use super::*;

/// The lines of `text` that still hold something after stripping.
fn kept(text: &str) -> Vec<String> {
    let s = strip_test_items(text);
    assert_eq!(s.text.len(), text.len());
    assert_eq!(s.text.lines().count(), text.lines().count());
    s.text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_test_module_with_a_body_is_blanked_whole() {
    let text =
        "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() { let s = \"}\"; }\n}\nfn c() {}\n";
    assert_eq!(kept(text), ["fn a() {}", "fn c() {}"]);
}

#[test]
fn a_declared_test_module_is_named_and_the_code_after_it_kept() {
    let text = "#[cfg(test)] mod props;\n#[cfg(test)]\npub(crate) mod test_util;\nuse a::b;\n";
    let s = strip_test_items(text);
    assert_eq!(s.test_modules, ["props", "test_util"]);
    assert_eq!(kept(text), ["use a::b;"]);
}

#[test]
fn a_test_function_inside_an_impl_ends_at_its_body() {
    let text = "impl A {\n    fn a() {}\n    #[cfg(test)]\n    #[allow(dead_code)]\n    fn fake() -> Self {\n        Self {}\n    }\n    fn b() {}\n}\n";
    assert_eq!(kept(text), ["impl A {", "fn a() {}", "fn b() {}", "}"]);
}

#[test]
fn an_item_without_a_body_ends_at_its_semicolon_and_never_leaves_its_block() {
    let text = "#[cfg(test)]\nconst N: [u8; 2] = [1, 2];\nfn a() {}\n";
    assert_eq!(kept(text), ["fn a() {}"]);
    let text = "fn a() {\n    #[cfg(test)]\n    let x = 1\n}\nfn b() {}\n";
    assert_eq!(kept(text), ["fn a() {", "}", "fn b() {}"]);
}

#[test]
fn only_test_configurations_count() {
    for (attr, test) in [
        ("#[cfg(test)]", true),
        ("# [ cfg ( test ) ]", true),
        ("#[cfg(all(test, feature = \"x\"))]", true),
        ("#[cfg(all(unix, test))]", true),
        ("#[cfg(not(test))]", false),
        ("#[cfg(any(test, feature = \"x\"))]", false),
        ("#[cfg(feature = \"test\")]", false),
        ("#[cfg_attr(test, derive(Debug))]", false),
    ] {
        let text = format!("{attr}\nfn f() {{}}\n");
        assert_eq!(kept(&text).is_empty(), test, "{attr}");
    }
}

#[test]
fn an_inner_attribute_blanks_the_rest_of_its_block() {
    assert_eq!(
        kept("#![cfg(test)]\nfn a() {}\nfn b() {}\n"),
        Vec::<String>::new()
    );
}

#[test]
fn attributes_in_comments_and_strings_do_not_count() {
    let text = "// #[cfg(test)]\nfn a() {}\nconst S: &str = \"#[cfg(test)]\";\nfn b() {}\n";
    assert_eq!(kept(text).len(), 4);
}

#[test]
fn module_files_follow_the_declaring_file() {
    assert_eq!(
        module_files("crates/x/src/watch/mod.rs", "props"),
        (
            "crates/x/src/watch/props.rs".to_owned(),
            "crates/x/src/watch/props/".to_owned()
        )
    );
    assert_eq!(
        module_files("crates/x/src/lib.rs", "test_util"),
        (
            "crates/x/src/test_util.rs".to_owned(),
            "crates/x/src/test_util/".to_owned()
        )
    );
    assert_eq!(
        module_files("crates/x/src/client.rs", "fake"),
        (
            "crates/x/src/client/fake.rs".to_owned(),
            "crates/x/src/client/fake/".to_owned()
        )
    );
    assert_eq!(
        module_files("main.rs", "r#t"),
        ("t.rs".to_owned(), "t/".to_owned())
    );
    assert_eq!(
        module_files("x.rs", "t"),
        ("x/t.rs".to_owned(), "x/t/".to_owned())
    );
}
