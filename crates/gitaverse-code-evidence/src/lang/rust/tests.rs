use super::*;
use crate::lang::lexer::{Mask, mask};

const SAMPLE: &str = r#"//! A module.
use crate::store::{self, Store as Backend, load};
use gitaverse_kernel::*;

/// A point.
#[derive(Debug)]
pub struct Point {
    /// Across.
    pub x: i32,
    y: i32,
}

pub(crate) enum Shape {
    Dot,
    Line(Point, Point),
}

pub trait Draw {
    fn draw(&self) -> String;
    const SIDES: u32;
}

impl Draw for Point {
    fn draw(&self) -> String {
        format!("{}", helper(self.x))
    }
    const SIDES: u32 = 0;
}

impl Point {
    pub fn new(x: i32) -> Self {
        Point { x, y: Backend::origin() }
    }
}

mod inner {
    pub fn deep() {}
}

pub const LIMIT: usize = 3;
static mut COUNT: u32 = 0;
type Pair = (i32, i32);

macro_rules! twice {
    ($e:expr) => { $e * 2 };
}

fn helper(v: i32) -> i32 {
    store::save(v);
    v.max(1)
}
"#;

struct Fixture {
    comments: String,
    structure: String,
    lines: LineIndex,
}

impl Fixture {
    fn new(text: &str) -> Self {
        Self {
            comments: mask(text, Mask::Comments),
            structure: mask(text, Mask::CommentsAndStrings),
            lines: LineIndex::new(text),
        }
    }

    fn texts(&self) -> Texts<'_> {
        Texts {
            comments: &self.comments,
            structure: &self.structure,
            lines: &self.lines,
        }
    }
}

/// `kind container::name` for each item.
fn names(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|i| {
            let kind = serde_json::to_value(i.kind).unwrap();
            match &i.container {
                Some(c) => format!("{} {c}::{}", kind.as_str().unwrap(), i.name),
                None => format!("{} {}", kind.as_str().unwrap(), i.name),
            }
        })
        .collect()
}

#[test]
fn syn_outlines_items_with_their_members_and_containers() {
    let f = Fixture::new(SAMPLE);
    let p = parse(SAMPLE).unwrap();
    let items = outline(&p, &f.texts(), &Arc::from("shapes"));
    assert_eq!(
        names(&items),
        [
            "struct Point",
            "field Point::x",
            "field Point::y",
            "enum Shape",
            "variant Shape::Dot",
            "variant Shape::Line",
            "trait Draw",
            "method Draw::draw",
            "const Draw::SIDES",
            "impl impl Draw for Point",
            "method Draw for Point::draw",
            "const Draw for Point::SIDES",
            "impl impl Point",
            "method Point::new",
            "module inner",
            "fn inner::deep",
            "const LIMIT",
            "static COUNT",
            "typeAlias Pair",
            "macro twice",
            "fn helper",
        ]
    );
    let point = &items[0];
    assert_eq!(point.vis, Visibility::Public);
    assert_eq!(point.lines, LineRange::between(5, 11));
    assert_eq!(point.sig, "pub struct Point");
    let shape = &items[3];
    assert_eq!(shape.vis, Visibility::Restricted);
    // Variants and trait items take their declaration's visibility.
    assert_eq!(items[4].vis, Visibility::Restricted);
    assert_eq!(items[7].vis, Visibility::Public);
    assert_eq!(items[7].parent, Some(6));
    assert_eq!(items[13].qualifier.as_deref(), Some("Point"));
    assert_eq!(items[13].sig, "pub fn new(x: i32) -> Self");
    assert_eq!(items[15].qualifier.as_deref(), Some("inner"));
    assert_eq!(items[20].qualifier.as_deref(), Some("shapes"));
    assert_eq!(items[16].sig, "pub const LIMIT: usize");
}

#[test]
fn comment_edits_do_not_change_hashes_but_string_edits_do() {
    let one = "/// One.\npub fn f() -> &'static str {\n    // note\n    \"x\"\n}\n";
    let two = "/// Two.\npub fn f() -> &'static str {\n    // other note\n    \"x\"\n}\n";
    let other_string = "/// One.\npub fn f() -> &'static str {\n    \"y\"\n}\n";
    let item = |t: &str| {
        let f = Fixture::new(t);
        let p = parse(t).unwrap();
        outline(&p, &f.texts(), &Arc::from("m")).remove(0)
    };
    let (ia, ib, ic) = (item(one), item(two), item(other_string));
    assert_eq!((ia.sig_hash, ia.body_hash), (ib.sig_hash, ib.body_hash));
    assert_eq!(ia.sig_hash, ic.sig_hash);
    assert_ne!(ia.body_hash, ic.body_hash);
}

#[test]
fn a_bom_or_shebang_keeps_byte_offsets() {
    let text = "#!/usr/bin/env run-cargo-script\n\npub fn main() {}\n";
    let f = Fixture::new(text);
    let p = parse(text).unwrap();
    let items = outline(&p, &f.texts(), &Arc::from("m"));
    assert_eq!(items[0].lines, LineRange::between(3, 3));
    let bom = "\u{feff}pub fn a() {}\n";
    let f = Fixture::new(bom);
    let items = outline(&parse(bom).unwrap(), &f.texts(), &Arc::from("m"));
    assert_eq!(items[0].sig, "pub fn a()");
    // An inner attribute is not a shebang.
    assert!(parse("#![allow(dead_code)]\nfn a() {}\n").is_some());
}

#[test]
fn text_that_does_not_parse_gives_none() {
    assert!(parse("pub fn f( {").is_none());
}

#[test]
fn the_scanner_finds_the_same_top_level_items_as_syn() {
    let f = Fixture::new(SAMPLE);
    let (items, impls) = scan_outline(&f.texts(), &Arc::from("shapes"));
    let syn_items = outline(&parse(SAMPLE).unwrap(), &f.texts(), &Arc::from("shapes"));
    let scanned = names(&items);
    let expected: Vec<String> = names(&syn_items)
        .into_iter()
        .filter(|n| !n.starts_with("field ") && !n.starts_with("variant "))
        .collect();
    assert_eq!(scanned, expected);
    // The same lines and signatures as syn for what both find.
    for it in &items {
        let twin = syn_items
            .iter()
            .find(|s| s.name == it.name && s.kind == it.kind && s.container == it.container)
            .unwrap();
        assert_eq!(it.lines.end(), twin.lines.end(), "{}", it.name);
        assert_eq!(it.sig, twin.sig, "{}", it.name);
    }
    assert_eq!(impls.len(), 1);
    assert_eq!(&*impls[0].trait_name, "Draw");
}

#[test]
fn the_scanner_survives_unbalanced_text() {
    let text = "pub fn ok() {}\npub fn broken( {\n    (1 + \n}\nstruct After;\n";
    let f = Fixture::new(text);
    let (items, _) = scan_outline(&f.texts(), &Arc::from("m"));
    assert!(names(&items).contains(&"fn ok".to_owned()));
}

#[test]
fn usage_reads_calls_uses_imports_and_impls_in_regions() {
    let f = Fixture::new(SAMPLE);
    let p = parse(SAMPLE).unwrap();
    let all = usage(&p, &f.lines, &[], true);
    let refs: Vec<String> = all
        .refs
        .iter()
        .map(|r| {
            format!(
                "{:?} {}{}@{}",
                r.kind,
                r.qualifier
                    .as_deref()
                    .map(|q| format!("{q}::"))
                    .unwrap_or_default(),
                r.name,
                r.line
            )
        })
        .collect();
    for want in [
        "Call helper@25",
        "MethodCall max@50",
        "Call store::save@49",
        "Use Backend@32",
        "Call Backend::origin@32",
        "Use Point@32",
        "Macro format@25",
    ] {
        assert!(refs.contains(&want.to_owned()), "{want} not in {refs:?}");
    }
    // Locals are not uses.
    assert!(!refs.iter().any(|r| r.ends_with(" v@49")), "{refs:?}");
    let imports: Vec<String> = all
        .imports
        .iter()
        .map(|i| {
            format!(
                "{}:{}:{}:{}:{}",
                i.root,
                i.modules.join("/"),
                i.name,
                i.binding,
                i.glob
            )
        })
        .collect();
    assert_eq!(
        imports,
        [
            "crate::store:store:false",
            "crate:store:Store:Backend:false",
            "crate:store:load:load:false",
            "gitaverse_kernel::*:*:true",
        ]
    );
    assert_eq!(all.impls.len(), 1);
    assert_eq!(all.impls[0].lines, LineRange::between(23, 28));
    // Only the lines of the regions.
    let some = usage(&p, &f.lines, &[LineRange::between(48, 51)], false);
    assert!(some.refs.iter().all(|r| (48..=51).contains(&r.line)));
    assert_ne!(some.refs.len(), 0);
    assert_eq!(some.imports.len(), 4, "imports are read everywhere");
}

#[test]
fn the_scanner_reads_usage_and_imports_too() {
    let text = "use crate::a::{b, c as d};\nfn f() {\n    let x = b(1);\n    x.go();\n    Thing::make();\n    m!(2);\n}\n";
    let f = Fixture::new(text);
    let u = scan_usage(&f.texts(), &[], true);
    let refs: Vec<String> = u
        .refs
        .iter()
        .map(|r| format!("{:?} {}", r.kind, r.name))
        .collect();
    assert!(refs.contains(&"Call b".to_owned()), "{refs:?}");
    assert!(refs.contains(&"MethodCall go".to_owned()), "{refs:?}");
    assert!(refs.contains(&"Use Thing".to_owned()), "{refs:?}");
    assert!(refs.contains(&"Call make".to_owned()), "{refs:?}");
    assert!(refs.contains(&"Macro m".to_owned()), "{refs:?}");
    assert!(
        !refs.iter().any(|r| r.ends_with(" f")),
        "a definition is not a call: {refs:?}"
    );
    let imports: Vec<String> = u
        .imports
        .iter()
        .map(|i| format!("{}:{}:{}", i.root, i.name, i.binding))
        .collect();
    assert_eq!(imports, ["crate:b:b", "crate:c:d"]);
}

#[test]
fn impl_headers_split_into_trait_and_type() {
    assert_eq!(
        split_impl_header("<T: Clone> Trait<T> for Wrapper<T> where T: Send"),
        (Some("Trait<T>".to_owned()), "Wrapper<T>".to_owned())
    );
    assert_eq!(split_impl_header("Point"), (None, "Point".to_owned()));
}

#[test]
fn regions_merge_and_answer_exactly() {
    let merged = crate::lang::merge_regions(vec![
        LineRange::between(10, 200),
        LineRange::between(5, 6),
        LineRange::between(7, 8),
        LineRange::between(300, 299),
        LineRange::between(150, 160),
        LineRange::between(250, 260),
    ]);
    assert_eq!(
        merged,
        [
            LineRange::between(5, 8),
            LineRange::between(10, 200),
            LineRange::between(250, 260)
        ]
    );
    // A line deep inside a long range, after many inner ranges.
    let mut many: Vec<LineRange> = (0..200)
        .map(|i| LineRange::between(20 + i * 4, 21 + i * 4))
        .collect();
    many.push(LineRange::between(10, 2000));
    let merged = crate::lang::merge_regions(many);
    assert!(in_regions(&merged, false, 1999));
    assert!(!in_regions(&merged, false, 2001));
    assert!(!in_regions(&merged, false, 9));
    assert!(in_regions(&[], true, 9));
}
