use super::*;
use crate::catalogue::catalogue;
use crate::source::prepare;
use gitaverse_arch_model::{FileRole, SourceFile};

fn source_uses(path: &str, text: &str) -> Vec<UseFact> {
    let files = [SourceFile {
        path: Arc::from(path),
        role: FileRole::Source,
        text: Arc::from(text),
    }];
    let cat = catalogue();
    let mut uses = Vec::new();
    for src in prepare(&files) {
        let imports = imports(&src);
        import_uses(&src, &imports, cat, &mut uses);
        string_uses(&src, cat, &mut uses);
        commands(&src, &imports, cat, &mut uses);
    }
    uses
}

fn products(uses: &[UseFact]) -> Vec<String> {
    uses.iter()
        .map(|u| {
            u.product
                .as_deref()
                .or(u.host.as_deref())
                .unwrap_or("")
                .to_owned()
        })
        .collect()
}

#[test]
fn urls_give_scheme_host_and_path() {
    let hits = urls("x https://User:pw@API.Example.io:8443/v2/a?b=1 and redis://cache:6379");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].scheme, "https");
    assert_eq!(hits[0].host, "api.example.io");
    assert_eq!(hits[0].path, "/v2/a");
    assert_eq!(hits[1].scheme, "redis");
    assert_eq!(hits[1].host, "cache");
    assert!(urls("a://b").iter().all(|h| h.scheme == "a"));
    assert_eq!(urls("://nothing"), []);
    assert!(
        urls("x_https://y").is_empty(),
        "a scheme glued to a word is no scheme"
    );
    assert_eq!(urls("http://${HOST}/v1")[0].host, "");
    assert_eq!(urls("http://[::1]:80/")[0].host, "[::1]");
}

#[test]
fn unknown_hosts_of_each_excluded_kind_are_ignored() {
    for host in [
        "example.com",
        "api.example.com",
        "shop.example",
        "svc.test",
        "x.invalid",
        "localhost",
        "app.local",
        "127.0.0.1",
        "10.0.0.5",
        "[::1]",
        "www.w3.org",
        "schema.org",
        "json-schema.org",
        "schemas.microsoft.com",
        "opensource.org",
        "www.apache.org",
        "creativecommons.org",
        "www.gnu.org",
        "docs.acme.io",
        "developer.mozilla.org",
        "acme.readthedocs.io",
        "docs.rs",
        "github.com",
        "registry.npmjs.org",
        "crates.io",
        "pypi.org",
        "cdn.jsdelivr.net",
        "",
        "nodot",
    ] {
        assert!(ignored_host(host), "{host}");
    }
    assert!(!ignored_host("api.parcel-partner.io"));
}

#[test]
fn an_unknown_host_counts_only_when_it_looks_like_an_api() {
    assert!(looks_like_api("api.acme.io", ""));
    assert!(looks_like_api("acme.io", "/api/orders"));
    assert!(looks_like_api("acme.io", "/v3/orders"));
    assert!(!looks_like_api("acme.io", "/v10/orders"));
    assert!(!looks_like_api("acme.io", "/apis"));
    assert!(!looks_like_api("www.acme.io", "/about"));
    let uses = source_uses(
        "src/a.ts",
        "const a = 'https://api.acme.io/x';\nconst b = 'https://www.acme.io/about';\nconst c = 'https://acme.io/v1/z';",
    );
    assert_eq!(products(&uses), ["api.acme.io", "acme.io"]);
    assert!(
        uses.iter()
            .all(|u| u.evidence.confidence == Confidence::Guess
                && u.category == ExternalCategory::ThirdPartyApi)
    );
}

#[test]
fn a_scheme_match_never_keeps_the_url() {
    let text = "const a = 'postgres://placeholder-value:placeholder-value@db.internal:5432/shop?sslmode=require';";
    let uses = source_uses("src/db.ts", text);
    assert_eq!(products(&uses), ["postgresql"]);
    assert_eq!(uses[0].evidence.matched.as_ref(), "scheme postgres://");
    assert_eq!(uses[0].via, UseVia::ConnectionScheme);
    let mut compose = Vec::new();
    text_schemes(
        "docker-compose.yml",
        "  # X: mysql://placeholder-value@a\n  Y: amqps://placeholder-value@mq/vhost\n",
        catalogue(),
        &mut compose,
    );
    assert_eq!(products(&compose), ["rabbitmq"]);
    assert_eq!(compose[0].evidence.matched.as_ref(), "scheme amqps://");
    assert_eq!(compose[0].evidence.lines.map(|l| l.start), Some(2));
}

#[test]
fn a_catalogue_host_keeps_only_the_host() {
    let uses = source_uses(
        "src/a.rs",
        "const U: &str = \"https://placeholder-value@api.stripe.com/v1/charges?key=placeholder-value\";",
    );
    assert_eq!(products(&uses), ["stripe"]);
    assert_eq!(uses[0].evidence.matched.as_ref(), "api.stripe.com");
}

#[test]
fn imports_of_js_and_rust() {
    let js = "import Stripe from 'stripe';\nimport '@sentry/node/init';\nconst m = require(\"@sendgrid/mail\");\nconst p = await import('pg');\nimport x from './local';\nimport fs from 'node:fs';\n// import 'mysql';\nconst s = \"import 'mongodb'\";";
    assert_eq!(
        products(&source_uses("src/a.ts", js)),
        ["stripe", "sentry", "sendgrid", "postgresql"]
    );
    let rs = "use keyring::Entry;\nfn f() { let _ = redis::Client::open; let _ = crate::redis::x; let _ = \"sentry::x\"; }\nextern crate lettre;";
    assert_eq!(
        products(&source_uses("src/a.rs", rs)),
        ["os-keychain", "redis", "smtp"]
    );
}

#[test]
fn commands_of_the_catalogue_programs() {
    let rs = format!(
        "fn f() {{ Command::new(\"git\"); Command::new(\"/usr/bin/docker\"); Command::new(\"{}\"); Command::new(\"ls\"); }}",
        ["cla", "ude"].concat()
    );
    let uses = source_uses("src/run.rs", &rs);
    assert_eq!(products(&uses), ["git", "docker", "claude-cli"]);
    assert!(
        uses.iter()
            .all(|u| u.category == ExternalCategory::LocalProgram && u.via == UseVia::Command)
    );
    let js = "import { execFile, exec } from 'node:child_process';\nexecFile('kubectl', ['get']);\nexec('terraform plan');\nre.exec('psql');";
    assert_eq!(
        products(&source_uses("src/a.ts", js)),
        ["kubectl", "terraform", "psql"]
    );
    let no_spawn = "const m = re.exec('git');";
    assert!(
        source_uses("src/a.ts", no_spawn).is_empty(),
        "without child_process, exec is no command"
    );
}

#[test]
fn development_and_member_dependencies_are_not_uses() {
    use gitaverse_arch_model::{DepFact, Ecosystem};
    let ev = |n: &str| evidence("package.json", None, n, "npm.dependency", Confidence::Exact);
    let dep = |name: &str, kind, member: Option<&str>| DepFact {
        name: Arc::from(name),
        kind,
        member_root: member.map(Arc::from),
        evidence: ev(name),
    };
    let pkg = PackageFact {
        ecosystem: Ecosystem::Npm,
        name: Arc::from("x"),
        root: Arc::from(""),
        manifest: Arc::from("package.json"),
        workspace_root: false,
        deps: vec![
            dep("stripe", DepKind::Normal, None),
            dep("pg", DepKind::Dev, None),
            dep("redis", DepKind::Build, None),
            dep("twilio", DepKind::Normal, Some("packages/twilio")),
        ],
        technology: Vec::new(),
        evidence: ev("x"),
    };
    let mut uses = Vec::new();
    dependencies(&[pkg], catalogue(), &mut uses);
    assert_eq!(products(&uses), ["stripe"]);
    assert_eq!(uses[0].evidence.detector.as_ref(), "externals.dependency");
    assert_eq!(uses[0].evidence.matched.as_ref(), "stripe");
}

fn matched(uses: &[UseFact]) -> Vec<(String, u32)> {
    uses.iter()
        .map(|u| {
            (
                u.evidence.matched.to_string(),
                u.evidence.lines.map_or(0, |l| l.start),
            )
        })
        .collect()
}

#[test]
fn a_literal_git_exe_in_rust_names_git() {
    let rs = "fn locate() -> &'static str {\n    \"git.exe\"\n}\n";
    let uses = source_uses("src/locate.rs", rs);
    assert_eq!(products(&uses), ["git"]);
    assert_eq!(matched(&uses), [("names git.exe".to_owned(), 2)]);
    let u = &uses[0];
    assert_eq!(u.via, UseVia::Command);
    assert_eq!(u.relation, RelationKind::Calls);
    assert_eq!(u.label.as_ref(), "runs");
    assert_eq!(u.evidence.detector.as_ref(), "externals.command");
    assert_eq!(u.evidence.confidence, Confidence::Heuristic);
}

#[test]
fn a_windows_path_ending_in_git_exe_names_git_in_lower_case() {
    let rs = "const DEFAULT: &str = \"C:\\\\Program Files\\\\Git\\\\cmd\\\\Git.EXE\";\nconst RAW: &str = r\"D:\\tools\\git.exe\";\n";
    let uses = source_uses("src/paths.rs", rs);
    assert_eq!(products(&uses), ["git", "git"]);
    assert_eq!(
        matched(&uses),
        [
            ("names git.exe".to_owned(), 1),
            ("names git.exe".to_owned(), 2)
        ]
    );
}

#[test]
fn docker_exe_in_typescript_names_docker() {
    let ts = "import { join } from 'node:path';\nexport const bin = (dir: string) => join(dir, 'Docker.exe');\nexport const tpl = (dir: string) => `${dir}/docker.exe`;\n";
    let uses = source_uses("src/bin.ts", ts);
    assert_eq!(products(&uses), ["docker", "docker"]);
    assert_eq!(
        matched(&uses),
        [
            ("names docker.exe".to_owned(), 2),
            ("names docker.exe".to_owned(), 3)
        ]
    );
}

#[test]
fn only_a_catalogue_program_dot_exe_is_a_hit() {
    for literal in [
        "git",
        "legit.exe",
        "git.exec",
        ".exe",
        "C:\\\\bin\\\\",
        "git.exe --version",
    ] {
        let rs = format!("const X: &str = \"{literal}\";\n");
        assert!(
            source_uses("src/a.rs", &rs).is_empty(),
            "{literal} is no use"
        );
    }
    for name in ["git", "legit", "git.exec", ".exe", "a/b/", "a\\git.exe x"] {
        assert_eq!(executable_of(name), None, "{name}");
    }
    assert_eq!(executable_of("a/b\\Git.Exe").as_deref(), Some("git"));
}

#[test]
fn one_use_per_line_and_product() {
    let rs = "const A: [&str; 3] = [\"git.exe\", \"bin/git.exe\", \"docker.exe\"];\nfn f() { Command::new(\"git.exe\"); }\n";
    let uses = source_uses("src/a.rs", rs);
    assert_eq!(
        matched(&uses),
        [
            ("runs git".to_owned(), 2),
            ("names git.exe".to_owned(), 1),
            ("names docker.exe".to_owned(), 1),
        ]
    );
}

#[test]
fn a_literal_in_a_comment_or_in_test_code_names_nothing() {
    let rs = "// let p = \"git.exe\";\n/* \"docker.exe\" */\n/// `\"ssh.exe\"`\nfn f() {}\n\n#[cfg(test)]\nmod tests {\n    const G: &str = \"git.exe\";\n}\n\n#[cfg(test)]\nfn helper() -> &'static str {\n    \"psql.exe\"\n}\n";
    assert_eq!(source_uses("src/a.rs", rs), []);
    let ts = "// const p = 'git.exe';\n/* 'docker.exe' */\nexport const x = 1;\n";
    assert_eq!(source_uses("src/a.ts", ts), []);
}
