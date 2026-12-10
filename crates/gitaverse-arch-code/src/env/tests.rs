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

fn code_names(path: &str, text: &str) -> Vec<(String, String)> {
    let files = [gitaverse_arch_model::SourceFile {
        path: Arc::from(path),
        role: gitaverse_arch_model::FileRole::Source,
        text: Arc::from(text),
    }];
    let mut names = Vec::new();
    let mut uses = Vec::new();
    for src in crate::source::prepare(&files) {
        code_facts(&src, crate::catalogue::catalogue(), &mut names, &mut uses);
    }
    names
        .iter()
        .map(|n| (n.name.to_string(), n.evidence.matched.to_string()))
        .collect()
}

#[test]
fn every_language_reads_names_its_own_way() {
    let py = "import os\na = os.environ[\"A_KEY\"]\nb = os.environ.get('B_URL', \"placeholder-value\")\nc = os.getenv(\"C_PORT\")\n# os.getenv(\"NOT_READ\")\nd = \"os.getenv('NOT_EITHER')\"\n";
    assert_eq!(
        code_names("app/settings.py", py),
        [
            ("A_KEY".to_owned(), "os.environ[\"A_KEY\"]".to_owned()),
            ("B_URL".to_owned(), "os.environ.get(\"B_URL\")".to_owned()),
            ("C_PORT".to_owned(), "os.getenv(\"C_PORT\")".to_owned()),
        ]
    );
    let go =
        "v := os.Getenv(\"G_ONE\")\n_, ok := os.LookupEnv(\"G_TWO\")\n// os.Getenv(\"G_NO\")\n";
    let names: Vec<String> = code_names("main.go", go)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, ["G_ONE", "G_TWO"]);
    let java = "String k = System.getenv(\"J_KEY\");\n/* System.getenv(\"J_NO\") */\n";
    let kotlin = "val k = System.getenv(\"K_KEY\") ?: \"placeholder-value\"\n";
    let cs = "var k = Environment.GetEnvironmentVariable(\"C_KEY\");\nvar s = @\"Environment.GetEnvironmentVariable(\"\"C_NO\"\")\";\n";
    for (path, text, want) in [
        ("A.java", java, "J_KEY"),
        ("A.kt", kotlin, "K_KEY"),
        ("Program.cs", cs, "C_KEY"),
    ] {
        let names: Vec<String> = code_names(path, text).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, [want], "{path}");
    }
    // Another language's way is no read.
    assert_eq!(code_names("main.go", "x := System.getenv(\"X\")\n"), []);
}
