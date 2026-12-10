use gitaverse_arch_model::{FileRole, SourceFile, TreeEntry};

use super::*;

fn run(files: &[(&str, &str)], tree: &[&str]) -> Facts {
    let files: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile {
            path: Arc::from(*path),
            role: FileRole::Manifest,
            text: Arc::from(*text),
        })
        .collect();
    let tree: Vec<TreeEntry> = tree
        .iter()
        .map(|p| TreeEntry {
            path: Arc::from(*p),
            size: None,
        })
        .collect();
    let input = Input::new(&tree, &files);
    let mut facts = Facts::default();
    detect(&input, &mut facts);
    facts
}

#[test]
fn require_blocks_single_lines_and_replace_lines_are_read() {
    let text = "module github.com/acme/shop // the shop\n\ngo 1.22\n\nrequire github.com/gin-gonic/gin v1.9.1\n\nrequire (\n\t\"github.com/stripe/stripe-go/v76\" v76.25.0\n\tgolang.org/x/sync v0.7.0 // indirect\n\tgithub.com/acme/shared v0.0.0\n)\n\nreplace github.com/acme/shared => ../shared\n\nreplace (\n\tgithub.com/old/x v1.0.0 => github.com/new/x v1.1.0\n)\n";
    let go_mod = parse(text);
    assert_eq!(go_mod.module, Some(("github.com/acme/shop".to_owned(), 1)));
    let requires: Vec<(&str, u32, bool)> = go_mod
        .requires
        .iter()
        .map(|r| (r.path.as_str(), r.line, r.indirect))
        .collect();
    assert_eq!(
        requires,
        [
            ("github.com/gin-gonic/gin", 5, false),
            ("github.com/stripe/stripe-go/v76", 8, false),
            ("golang.org/x/sync", 9, true),
            ("github.com/acme/shared", 10, false),
        ]
    );
    assert_eq!(
        go_mod.replaces,
        [
            Replace {
                from: "github.com/acme/shared".to_owned(),
                to: "../shared".to_owned()
            },
            Replace {
                from: "github.com/old/x".to_owned(),
                to: "github.com/new/x".to_owned()
            },
        ]
    );
}

#[test]
fn an_indirect_requirement_is_no_dependency_and_a_local_replace_names_a_member() {
    let facts = run(
        &[
            (
                "api/go.mod",
                "module github.com/acme/api\n\nrequire (\n\tgithub.com/acme/shared v0.0.0\n\tgolang.org/x/sync v0.7.0 // indirect\n\tgithub.com/stripe/stripe-go/v76 v76.0.0\n)\n\nreplace github.com/acme/shared => ../shared\n",
            ),
            ("shared/go.mod", "module github.com/acme/shared\n"),
        ],
        &["api/main.go"],
    );
    let api = &facts.packages[0];
    let deps: Vec<(&str, Option<&str>)> = api
        .deps
        .iter()
        .map(|d| (&*d.name, d.member_root.as_deref()))
        .collect();
    assert_eq!(
        deps,
        [
            ("github.com/acme/shared", Some("shared")),
            ("github.com/stripe/stripe-go/v76", None),
        ]
    );
    let cmd = &facts.deployables[0];
    assert_eq!(
        (&*cmd.name, cmd.kind, cmd.kind_confidence),
        ("api", ContainerKind::Cli, Confidence::Guess)
    );
    assert_eq!(&*cmd.evidence.matched, "command \"api\" (main.go)");
}

#[test]
fn commands_take_their_kind_from_the_module_and_their_name() {
    let facts = run(
        &[(
            "go.mod",
            "module example.com/shop/v2\n\nrequire (\n\tgithub.com/labstack/echo/v4 v4.12.0\n\tgithub.com/spf13/cobra v1.8.0\n)\n",
        )],
        &[
            "cmd/server/main.go",
            "cmd/shopctl/main.go",
            "cmd/server/routes.go",
            "internal/cmd/x/main.go",
            "tools/go.mod",
            "tools/cmd/gen/main.go",
        ],
    );
    let kinds: Vec<(&str, ContainerKind, Confidence)> = facts
        .deployables
        .iter()
        .map(|d| (&*d.name, d.kind, d.kind_confidence))
        .collect();
    assert_eq!(
        kinds,
        [
            ("server", ContainerKind::Api, Confidence::Heuristic),
            ("shopctl", ContainerKind::Cli, Confidence::Guess),
        ]
    );
    assert_eq!(
        &*facts.packages[0].technology,
        [Arc::from("Go"), Arc::from("Echo"), Arc::from("Cobra")]
    );
    assert_eq!(command_name("example.com/shop/v2"), "shop");
    assert_eq!(without_major("github.com/x/v1beta"), "github.com/x/v1beta");
}

#[test]
fn a_go_mod_without_a_module_is_a_note() {
    let facts = run(&[("go.mod", "go 1.22\n")], &[]);
    assert_eq!(facts.packages, []);
    assert_eq!(facts.notes.len(), 1);
}
