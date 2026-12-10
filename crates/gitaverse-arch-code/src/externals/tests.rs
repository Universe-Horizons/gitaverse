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
        aws_clients(&src, &imports, cat, &mut uses);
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

#[test]
fn a_literal_that_is_a_catalogue_host_gives_its_product() {
    let rs = "fn hosts() -> Vec<String> {\n    vec![\"gitlab.com\".to_owned()]\n}\nfn matches(h: &str) -> bool {\n    h == \"GitLab.com:443\"\n}\n";
    let uses = source_uses("src/lib.rs", rs);
    assert_eq!(products(&uses), ["gitlab-api", "gitlab-api"]);
    assert_eq!(
        matched(&uses),
        [("gitlab.com".to_owned(), 2), ("gitlab.com".to_owned(), 5)]
    );
    for u in &uses {
        assert_eq!(u.name.as_ref(), "GitLab API");
        assert_eq!(u.category, ExternalCategory::SourceHosting);
        assert_eq!(u.via, UseVia::Url);
        assert_eq!(u.evidence.detector.as_ref(), "externals.host");
        assert_eq!(u.evidence.confidence, Confidence::Heuristic);
    }
}

#[test]
fn a_bare_host_under_a_catalogue_suffix_gives_its_product() {
    let ts = "export const HOOKS_HOST = 'hooks.slack.com';\nexport const ROOT_DOMAIN = \"slack.com.\";\n";
    let uses = source_uses("src/notify.ts", ts);
    assert_eq!(products(&uses), ["slack-api", "slack-api"]);
    assert_eq!(
        matched(&uses),
        [
            ("hooks.slack.com".to_owned(), 1),
            ("slack.com".to_owned(), 2)
        ]
    );
}

#[test]
fn a_bare_host_gives_the_same_fact_as_a_url_with_it() {
    let bare = source_uses("src/a.rs", "const HOST: &str = \"gitlab.com\";\n");
    let url = source_uses(
        "src/a.rs",
        "const HOST: &str = \"https://gitlab.com/api/v4\";\n",
    );
    assert_eq!(bare, url);
}

#[test]
fn only_a_whole_known_host_is_a_use() {
    for literal in [
        "docs.gitlab.com",
        "notgitlab.com",
        "gitlab.com/group/project",
        "clone it from gitlab.com today",
        "gitlab .com",
        "git@gitlab.com",
        "{host}",
        "gitlab.com:",
        "gitlab.com:https",
        "-gitlab.com",
        "gitlab-.com",
        "gitlab..com",
        "api.acme.io",
        "gitlab",
    ] {
        let rs = format!("const HOST: &str = \"{literal}\";\n");
        assert!(
            source_uses("src/a.rs", &rs).is_empty(),
            "{literal} is no use"
        );
    }
    let ts = "const host = `${name}.gitlab.com`;\nconst url = `{host}`;\n";
    assert_eq!(source_uses("src/a.ts", ts), []);
}

#[test]
fn bare_host_reads_one_host_name_and_nothing_else() {
    assert_eq!(bare_host(" GitLab.COM:443 ").as_deref(), Some("gitlab.com"));
    assert_eq!(bare_host("gitlab.com.").as_deref(), Some("gitlab.com"));
    assert_eq!(bare_host("a-b.c9").as_deref(), Some("a-b.c9"));
    let longest = format!("{}.{}", "a".repeat(63), ["b"; 95].join("."));
    assert_eq!(longest.len(), 253);
    assert_eq!(bare_host(&longest).as_deref(), Some(longest.as_str()));
    for no in [
        "",
        "gitlab",
        "gitlab.com/x",
        "gitlab.com:443:1",
        "gitlab .com",
        "user@gitlab.com",
        "{host}",
        "gitlab_x.com",
        ".gitlab.com",
        "gitlab.com..",
        "-a.com",
        "a-.com",
        "a.b:",
        "a.b:-1",
    ] {
        assert_eq!(bare_host(no), None, "{no}");
    }
    assert_eq!(bare_host(&format!("a{longest}")), None, "254 bytes");
}

#[test]
fn a_bare_host_in_a_comment_or_in_test_code_names_nothing() {
    let rs = "// let h = \"gitlab.com\";\n/// `\"gitlab.com\"`\nfn f() {}\n\n#[cfg(test)]\nmod tests {\n    const H: &str = \"gitlab.com\";\n}\n";
    assert_eq!(source_uses("src/a.rs", rs), []);
}

/// The clone dialog's providers, as `crates/gitaverse-ui-overlays/src/modals/clone.rs` writes
/// them: display text, bound to a constant whose name says nothing of hosts.
const CLONE_DIALOG: &str = r#"/// The hosting accounts offered at the top.
pub const CLONE_PROVIDERS: [(&str, &str); 3] = [
    ("GitHub", "3 accounts"),
    ("GitLab", "gitlab.com"),
    ("Gitea", "git.home.lan"),
];
"#;

/// The GitLab adapter, as `crates/gitaverse-adapter-hosting-gitlab/src/lib.rs` writes it: the
/// factory's default hosts and the host it answers for.
const GITLAB_ADAPTER: &str = r#"pub fn create_gitlab_provider(options: GitlabProviderOptions) -> GitlabProviderFactory {
    GitlabProviderFactory {
        retry: options.retry,
        default_hosts: vec!["gitlab.com".to_owned()],
    }
}

impl ProviderFactory for GitlabProviderFactory {
    fn display_name(&self) -> &'static str {
        "GitLab"
    }

    fn matches(&self, host: &str) -> bool {
        let lower = host.to_lowercase();
        lower.strip_suffix(":443").unwrap_or(&lower) == "gitlab.com"
    }
}
"#;

#[test]
fn the_clone_dialogs_hint_is_no_use() {
    assert_eq!(source_uses("src/modals/clone.rs", CLONE_DIALOG), []);
}

#[test]
fn the_gitlab_adapters_hosts_are_uses() {
    let uses = source_uses("src/lib.rs", GITLAB_ADAPTER);
    assert_eq!(products(&uses), ["gitlab-api", "gitlab-api"]);
    assert_eq!(
        matched(&uses),
        [("gitlab.com".to_owned(), 4), ("gitlab.com".to_owned(), 15)]
    );
}

#[test]
fn user_facing_text_naming_a_host_is_no_use() {
    for rs in [
        "const HINT: &str = \"gitlab.com\";\n",
        "pub static LABEL: &str = \"gitlab.com\";\n",
        "let placeholder: String = String::from(\"gitlab.com\");\n",
        "Field { label: \"Host\", hint: \"gitlab.com\" }\n",
        "ui.label(\"gitlab.com\");\n",
        "let t = tooltip(Some(\"gitlab.com\"));\n",
        "fn hint() -> &'static str { \"gitlab.com\" }\n",
        "fn host_label(k: Kind) -> &'static str { match k { Kind::GitLab => \"gitlab.com\" } }\n",
        "fn f() { return \"gitlab.com\"; }\n",
        "const PROVIDERS: [&str; 2] = [\"GitHub\", \"gitlab.com\"];\n",
    ] {
        assert_eq!(source_uses("src/a.rs", rs), [], "{rs}");
    }
    for ts in [
        "export const placeholder = 'gitlab.com';\n",
        "const field = { label: 'GitLab', hint: \"gitlab.com\" };\n",
        "const el = <input host={x} placeholder=\"gitlab.com\" />;\n",
        "showMessage('gitlab.com');\n",
    ] {
        assert_eq!(source_uses("src/a.tsx", ts), [], "{ts}");
    }
}

#[test]
fn a_bare_host_where_the_code_keeps_or_tests_a_host_is_a_use() {
    for rs in [
        "pub(crate) const AZURE_HOST: &str = \"gitlab.com\";\n",
        "const DOT_COM_HOSTS: [&str; 2] = [\"github.com\", \"gitlab.com\"];\n",
        "static API_BASE: &str = r#\"gitlab.com\"#;\n",
        "let base_url: Option<&str> = Some(\"gitlab.com\");\n",
        "Self { hosts: vec![HOST.to_owned(), \"gitlab.com\".to_owned()] }\n",
        "self.host = \"gitlab.com\".into();\n",
        "if lower_host == \"gitlab.com\" {}\n",
        "if \"gitlab.com\" != h {}\n",
        "h.eq_ignore_ascii_case(\"gitlab.com\")\n",
        "builder.with_host(\"gitlab.com\");\n",
        "self.hosts.push(\"gitlab.com\".to_owned());\n",
        "fn default_host() -> &'static str { \"gitlab.com\" }\n",
        "fn hosts() -> Vec<String> { vec![\"gitlab.com\".to_owned()] }\n",
    ] {
        assert_eq!(
            products(&source_uses("src/a.rs", rs)),
            ["gitlab-api"],
            "{rs}"
        );
    }
    for ts in [
        "export const GITLAB_HOST = 'gitlab.com';\n",
        "const cfg = { apiHost: 'gitlab.com', label: 'GitLab' };\n",
        "const cfg = { \"baseURL\": 'gitlab.com' };\n",
        "if (h === 'gitlab.com') {}\n",
        "const el = <Remote host=\"gitlab.com\" />;\n",
        "function serverName() { return 'x'; }\nfunction defaultHost() {\n  return 'gitlab.com';\n}\n",
    ] {
        assert_eq!(
            products(&source_uses("src/a.tsx", ts)),
            ["gitlab-api"],
            "{ts}"
        );
    }
}

#[test]
fn a_name_says_host_by_its_words() {
    use super::place::names_a_host;
    for yes in [
        "host",
        "HOSTS",
        "default_hosts",
        "DOT_COM_HOSTS",
        "apiBaseURL",
        "baseUrl",
        "ENDPOINT",
        "serverName",
        "allowed-origins",
        "hostname",
    ] {
        assert!(names_a_host(yes), "{yes}");
    }
    for no in [
        "hint",
        "label",
        "CLONE_PROVIDERS",
        "ghost",
        "hostile",
        "database",
        "capital",
        "placeholder",
    ] {
        assert!(!names_a_host(no), "{no}");
    }
}

/// A package of `eco` whose manifest is `manifest`, with `deps` as `(name, kind, member root)`.
fn package_of(
    eco: gitaverse_arch_model::Ecosystem,
    manifest: &str,
    deps: &[(&str, DepKind, Option<&str>)],
) -> PackageFact {
    let ev = |n: &str| evidence(manifest, None, n, "test.dependency", Confidence::Exact);
    PackageFact {
        ecosystem: eco,
        name: Arc::from("x"),
        root: Arc::from(""),
        manifest: Arc::from(manifest),
        workspace_root: false,
        deps: deps
            .iter()
            .map(|&(name, kind, member)| gitaverse_arch_model::DepFact {
                name: Arc::from(name),
                kind,
                member_root: member.map(Arc::from),
                evidence: ev(name),
            })
            .collect(),
        technology: Vec::new(),
        evidence: ev("x"),
    }
}

fn dependency_uses(pkg: PackageFact) -> Vec<String> {
    let mut uses = Vec::new();
    dependencies(&[pkg], catalogue(), &mut uses);
    products(&uses)
}

#[test]
fn python_dependencies_match_by_their_distribution_name() {
    use gitaverse_arch_model::Ecosystem;
    let pkg = package_of(
        Ecosystem::Python,
        "requirements.txt",
        &[
            ("psycopg2-binary", DepKind::Normal, None),
            ("Django", DepKind::Normal, None),
            ("Sentry_SDK", DepKind::Normal, None),
            ("pynamodb", DepKind::Normal, None),
            ("mysqlclient", DepKind::Dev, None),
            ("stripe", DepKind::Normal, Some("libs/stripe")),
        ],
    );
    assert_eq!(
        dependency_uses(pkg),
        ["postgresql", "sentry", "aws-dynamodb"]
    );
}

#[test]
fn go_dependencies_match_whatever_their_major_version() {
    use gitaverse_arch_model::Ecosystem;
    let pkg = package_of(
        Ecosystem::Go,
        "go.mod",
        &[
            ("github.com/stripe/stripe-go/v76", DepKind::Normal, None),
            ("github.com/stripe/stripe-go/v81", DepKind::Normal, None),
            ("github.com/jackc/pgx/v4", DepKind::Normal, None),
            ("github.com/redis/go-redis/v9", DepKind::Normal, None),
            (
                "github.com/aws/aws-sdk-go-v2/service/dynamodb",
                DepKind::Normal,
                None,
            ),
            ("github.com/aws/aws-sdk-go-v2", DepKind::Normal, None),
            ("github.com/go-sql-driver/mysql", DepKind::Dev, None),
            ("github.com/lib/pq", DepKind::Normal, Some("internal/pq")),
        ],
    );
    assert_eq!(
        dependency_uses(pkg),
        ["stripe", "stripe", "postgresql", "redis", "aws-dynamodb"]
    );
}

#[test]
fn maven_and_gradle_dependencies_match_by_group_and_artifact() {
    use gitaverse_arch_model::Ecosystem;
    for eco in [Ecosystem::Maven, Ecosystem::Gradle] {
        let pkg = package_of(
            eco,
            "pom.xml",
            &[
                ("com.stripe:stripe-java", DepKind::Normal, None),
                (
                    "org.springframework.boot:spring-boot-starter-amqp",
                    DepKind::Normal,
                    None,
                ),
                ("Software.Amazon.AWSSDK:DynamoDB", DepKind::Normal, None),
                (
                    "org.springframework.boot:spring-boot-starter-web",
                    DepKind::Normal,
                    None,
                ),
                ("com.mysql:mysql-connector-j", DepKind::Dev, None),
                ("org.postgresql:postgresql", DepKind::Normal, Some("db")),
            ],
        );
        assert_eq!(
            dependency_uses(pkg),
            ["stripe", "rabbitmq", "aws-dynamodb"],
            "{eco:?}"
        );
    }
}

#[test]
fn dotnet_dependencies_match_by_package_id() {
    use gitaverse_arch_model::Ecosystem;
    let pkg = package_of(
        Ecosystem::DotNet,
        "Api.csproj",
        &[
            ("SendGrid", DepKind::Normal, None),
            ("stripe.net", DepKind::Normal, None),
            ("AWSSDK.DynamoDBv2", DepKind::Normal, None),
            ("Microsoft.AspNetCore.OpenApi", DepKind::Normal, None),
            ("StackExchange.Redis", DepKind::Dev, None),
            ("Npgsql", DepKind::Normal, Some("src/Data")),
        ],
    );
    assert_eq!(dependency_uses(pkg), ["sendgrid", "stripe", "aws-dynamodb"]);
}

#[test]
fn imports_of_python_go_java_kotlin_and_csharp() {
    let py = "import os, stripe\nimport google.cloud.storage as gcs\nfrom MySQLdb import connect\nfrom slack_sdk.web import WebClient\nfrom . import models\nfrom .redis import cache\n# import twilio\ns = \"import pymongo\"\n";
    assert_eq!(
        products(&source_uses("app/a.py", py)),
        ["stripe", "google-cloud-storage", "mysql", "slack-api"]
    );
    let go = "package main\n\nimport \"github.com/stripe/stripe-go/v81/checkout/session\"\n\nimport (\n\t\"fmt\"\n\tpg \"github.com/jackc/pgx/v5/pgxpool\"\n\t// \"github.com/lib/pq\"\n\t_ \"github.com/go-sql-driver/mysql\"\n)\n\nvar s = `import \"github.com/redis/go-redis/v9\"`\n";
    assert_eq!(
        products(&source_uses("main.go", go)),
        ["stripe", "postgresql", "mysql"]
    );
    let java = "import com.stripe.model.Charge;\nimport static software.amazon.awssdk.services.s3.S3Client.create;\nimport org.springframework.data.redis.core.*;\n// import com.twilio.Twilio;\nimport java.util.List;\n";
    assert_eq!(
        products(&source_uses("src/A.java", java)),
        ["stripe", "aws-s3", "redis"]
    );
    let kotlin = "import com.sendgrid.SendGrid as Mailer\nimport io.lettuce.core.RedisClient\n";
    assert_eq!(
        products(&source_uses("src/A.kt", kotlin)),
        ["sendgrid", "redis"]
    );
    let cs = "using SendGrid.Helpers.Mail;\nusing Amazon.DynamoDBv2;\nglobal using Stripe;\nusing Pg = Npgsql;\nusing System.Text;\n// using Twilio;\nusing (var x = Open()) { }\n";
    assert_eq!(
        products(&source_uses("Program.cs", cs)),
        ["sendgrid", "aws-dynamodb", "stripe", "postgresql"]
    );
    let shown: Vec<String> = source_uses("Program.cs", "using SendGrid;\n")
        .iter()
        .map(|u| u.evidence.matched.to_string())
        .collect();
    assert_eq!(shown, ["using SendGrid"]);
}

#[test]
fn boto3_clients_name_their_aws_service() {
    let py = "import boto3\n\ns3 = boto3.client(\"s3\")\ntable = boto3.resource('dynamodb').Table('t')\nq = session.client(service_name=\"sqs\")\n# boto3.client(\"sns\")\nlog = boto3.client(\"logs\")\n";
    let uses = source_uses("app/aws.py", py);
    assert_eq!(products(&uses), ["aws-s3", "aws-dynamodb", "aws-sqs"]);
    assert_eq!(uses[0].evidence.matched.as_ref(), "boto3 client \"s3\"");
    let no_sdk = "s3 = thing.client(\"s3\")\n";
    assert!(
        source_uses("app/other.py", no_sdk).is_empty(),
        "without boto3, a client call names nothing"
    );
}
