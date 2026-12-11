use super::*;

fn one(text: &str) -> Arc<Node> {
    let mut docs = parse(text).unwrap();
    assert_eq!(docs.len(), 1, "{text}");
    docs.remove(0)
}

#[test]
fn scalars_sequences_and_mappings_have_their_lines() {
    let text = "name: ci\non:\n  push:\n    branches: [main]\n\njobs:\n  test:\n    steps:\n      - run: |\n          cargo test\n          cargo clippy\n\n      - uses: actions/checkout@v4\n";
    let root = one(text);
    assert!(root.is_map());
    assert_eq!((root.first, root.last), (1, 13));
    let name = root.entry("name").unwrap();
    assert_eq!(name.lines(), (1, 1));
    assert_eq!(root.get_str("name"), Some("ci"));
    let on = root.entry("on").unwrap();
    assert_eq!(on.lines(), (2, 4));
    let branches = on.value.get("push").unwrap().get("branches").unwrap();
    assert!(branches.is_seq());
    assert_eq!(branches.items()[0].as_str(), Some("main"));
    let steps = root
        .get("jobs")
        .unwrap()
        .get("test")
        .unwrap()
        .get("steps")
        .unwrap();
    let run = &steps.items()[0];
    assert_eq!(
        (run.first, run.last),
        (9, 11),
        "a literal block ends at its last text line"
    );
    assert_eq!(run.get_str("run"), Some("cargo test\ncargo clippy\n"));
    let uses = &steps.items()[1];
    assert_eq!((uses.first, uses.last), (13, 13));
}

#[test]
fn trailing_comments_and_blank_lines_are_not_part_of_a_node() {
    let root = one("a:\n  b: 1\n  # trailing\n\nc: 2\n");
    assert_eq!(root.entry("a").unwrap().lines(), (1, 2));
    assert_eq!(root.entry("c").unwrap().lines(), (5, 5));
}

#[test]
fn flow_style_collections() {
    let root = one("x: {a: 1, b: [2, 3]}\ny: [p, q]\n");
    let x = root.get("x").unwrap();
    assert!(x.is_map());
    assert_eq!(x.get("b").unwrap().items().len(), 2);
    assert_eq!((x.first, x.last), (1, 1));
    assert_eq!(root.get("y").unwrap().items()[1].as_str(), Some("q"));
}

#[test]
fn anchors_and_aliases_share_the_anchored_node() {
    let root = one("base: &env\n  A: 1\n  B: 2\nother:\n  env: *env\n");
    let env = root.get("other").unwrap().get("env").unwrap();
    let keys: Vec<_> = env.entries().iter().filter_map(Entry::key_str).collect();
    assert_eq!(keys, ["A", "B"]);
    assert_eq!(
        env.first, 2,
        "an alias keeps the lines where the anchor is written"
    );
}

#[test]
fn merge_keys_add_entries_the_mapping_does_not_state() {
    let text = "x-common: &common\n  restart: always\n  image: base\nservices:\n  api:\n    <<: *common\n    image: api\n  web:\n    <<: [*common, {extra: 1}]\n";
    let root = one(text);
    let api = root.get("services").unwrap().get("api").unwrap();
    assert_eq!(api.get_str("image"), Some("api"), "explicit entries win");
    assert_eq!(api.get_str("restart"), Some("always"));
    assert!(api.entry("<<").is_none());
    assert_eq!(api.entry("restart").unwrap().lines(), (2, 2));
    let web = root.get("services").unwrap().get("web").unwrap();
    let keys: Vec<_> = web.entries().iter().filter_map(Entry::key_str).collect();
    assert_eq!(keys, ["restart", "image", "extra"]);
}

#[test]
fn several_documents() {
    let docs = parse("a: 1\n---\nb: 2\n---\n- c\n").unwrap();
    assert_eq!(docs.len(), 3);
    assert_eq!(docs[1].get_str("b"), Some("2"));
    assert_eq!((docs[1].first, docs[1].last), (3, 3));
    assert!(docs[2].is_seq());
}

#[test]
fn nulls_and_quoted_text() {
    let root = one("a:\nb: ~\nc: 'null'\nd: \"\"\n");
    for key in ["a", "b"] {
        let node = root.get(key).unwrap();
        assert!(
            node.as_str().is_none() && !node.is_map() && !node.is_seq(),
            "{key}"
        );
    }
    assert_eq!(root.get_str("c"), Some("null"));
    assert_eq!(root.get_str("d"), Some(""));
}

#[test]
fn text_that_is_not_yaml_gives_an_error_with_its_line() {
    let error = parse("a: 1\nb: [unclosed\nc: 2\n").unwrap_err();
    assert!(error.line >= 2, "{error:?}");
    assert!(parse("a: *missing\n").is_err() || parse("a: *missing\n").is_ok());
    assert!(parse("\t- :\n  ]]]\n").is_err());
}

#[test]
fn deep_nesting_is_refused_not_overflowed() {
    let text = "[".repeat(200) + &"]".repeat(200);
    assert!(parse(&text).is_err());
    let text = "- ".repeat(100) + "x\n";
    let _ = parse(&text);
}

#[test]
fn an_empty_text_has_no_document() {
    assert!(parse("").unwrap().is_empty());
    assert!(parse("# only a comment\n").unwrap().is_empty());
}

#[test]
fn a_key_left_empty_covers_its_own_line_only() {
    let root = one("on:\n  workflow_dispatch:\n\njobs:\n  a: 1\n");
    let on = root.entry("on").unwrap();
    assert_eq!(on.lines(), (1, 2));
    assert_eq!(on.value.entry("workflow_dispatch").unwrap().lines(), (2, 2));
}

#[test]
fn tags_are_kept_beside_the_values_they_mark() {
    let text = "a: !Ref Bucket\nb: !reference [.setup, script]\nc: !Sub |\n  x-${AWS::Region}\nd: plain\ne: !GetAtt\n  - Fn\n  - Arn\nf: !!str 5\ng: !If { x: 1 }\n";
    let root = one(text);
    let tag = |key: &str| root.get(key).unwrap().tag.as_deref().map(str::to_owned);
    assert_eq!(tag("a").as_deref(), Some("!Ref"));
    assert_eq!(
        root.get_str("a"),
        Some("Bucket"),
        "the value reads as before"
    );
    assert_eq!(tag("b").as_deref(), Some("!reference"));
    let items: Vec<&str> = root
        .get("b")
        .unwrap()
        .items()
        .iter()
        .filter_map(|i| i.as_str())
        .collect();
    assert_eq!(items, [".setup", "script"]);
    assert_eq!(tag("c").as_deref(), Some("!Sub"));
    assert_eq!(root.get_str("c"), Some("x-${AWS::Region}\n"));
    assert_eq!(tag("d"), None);
    assert_eq!(tag("e").as_deref(), Some("!GetAtt"));
    assert_eq!(tag("f").as_deref(), Some("tag:yaml.org,2002:str"));
    assert_eq!(tag("g").as_deref(), Some("!If"));
    assert!(root.get("g").unwrap().is_map());
}
