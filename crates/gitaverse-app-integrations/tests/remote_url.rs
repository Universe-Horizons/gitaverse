//! Port of `integrations/remote-url.test.ts` and `remote-url.prop.test.ts`: remote URL parsing
//! and repository ids.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

use std::sync::Arc;

use gitaverse_app_integrations::{
    generic_repo_id, parse_remote_url, repo_full_name, repo_id_of_remote, same_repo,
};
use gitaverse_ports::{
    HostedRepoId, HostingProviderPort, ProviderContext, ProviderFactory, RemotePathInput,
    RemotePathMatch, RemoteScheme,
};
use proptest::prelude::*;

fn id(host: &str, owner: &str, name: &str) -> HostedRepoId {
    HostedRepoId {
        host: host.into(),
        owner: owner.into(),
        name: name.into(),
    }
}

#[test]
fn parse_remote_url_accepts_every_git_url_form() {
    use RemoteScheme::{Git, Http, Https, Ssh};
    let rows: [(&str, RemoteScheme, &str, &str); 26] = [
        (
            "https://github.com/acme/app.git",
            Https,
            "github.com",
            "acme/app",
        ),
        (
            "https://github.com/acme/app",
            Https,
            "github.com",
            "acme/app",
        ),
        (
            "https://github.com/acme/app/",
            Https,
            "github.com",
            "acme/app",
        ),
        (
            "https://GitHub.COM/Acme/App.GIT",
            Https,
            "github.com",
            "Acme/App",
        ),
        (
            "http://git.local:8080/a/b.git",
            Http,
            "git.local:8080",
            "a/b",
        ),
        (
            "https://ghe.example.com:443/acme/app.git",
            Https,
            "ghe.example.com",
            "acme/app",
        ),
        (
            "https://user:fake-pass@github.com/acme/app.git",
            Https,
            "github.com",
            "acme/app",
        ),
        (
            "https://oauth2:fake-tok@gitlab.com/group/sub/app.git",
            Https,
            "gitlab.com",
            "group/sub/app",
        ),
        (
            "ssh://git@github.com/acme/app.git",
            Ssh,
            "github.com",
            "acme/app",
        ),
        (
            "ssh://git@github.com:22/acme/app.git",
            Ssh,
            "github.com",
            "acme/app",
        ),
        (
            "ssh://git@bitbucket.example.com:7999/prj/app.git",
            Ssh,
            "bitbucket.example.com:7999",
            "prj/app",
        ),
        (
            "git+ssh://git@github.com/acme/app.git",
            Ssh,
            "github.com",
            "acme/app",
        ),
        (
            "ssh+git://git@github.com/acme/app.git",
            Ssh,
            "github.com",
            "acme/app",
        ),
        (
            "git://github.com/acme/app.git",
            Git,
            "github.com",
            "acme/app",
        ),
        ("git@github.com:acme/app.git", Ssh, "github.com", "acme/app"),
        ("github.com:acme/app.git", Ssh, "github.com", "acme/app"),
        (
            "git@ssh.dev.azure.com:v3/org/proj/repo",
            Ssh,
            "ssh.dev.azure.com",
            "v3/org/proj/repo",
        ),
        (
            "org@vs-ssh.visualstudio.com:v3/org/proj/repo",
            Ssh,
            "vs-ssh.visualstudio.com",
            "v3/org/proj/repo",
        ),
        (
            "https://dev.azure.com/org/proj/_git/repo",
            Https,
            "dev.azure.com",
            "org/proj/_git/repo",
        ),
        (
            "https://host/scm/PRJ/repo.git",
            Https,
            "host",
            "scm/PRJ/repo",
        ),
        ("https://host/a%20b/c.git", Https, "host", "a b/c"),
        ("ssh://git@host/~user/repo.git", Ssh, "host", "repo"),
        (
            "  https://github.com/acme/app.git \n",
            Https,
            "github.com",
            "acme/app",
        ),
        ("git@[::1]:acme/app.git", Ssh, "[::1]", "acme/app"),
        (
            "https://[2001:db8::1]:8443/acme/app",
            Https,
            "[2001:db8::1]:8443",
            "acme/app",
        ),
        (
            "https://gitea.例え.jp/acme/app",
            Https,
            "gitea.例え.jp",
            "acme/app",
        ),
    ];
    for (url, scheme, host, path) in rows {
        assert_eq!(
            parse_remote_url(url),
            Some(RemotePathInput {
                host: host.into(),
                path: path.into(),
                scheme
            }),
            "{url}"
        );
    }
}

#[test]
fn parse_remote_url_rejects_local_paths_and_malformed_urls() {
    let long = format!("https://h/{}x", "a/".repeat(3000));
    let rows = [
        "",
        "   ",
        "/home/me/repo",
        "./repo",
        "../repo",
        "C:\\repos\\app",
        "C:/repos/app",
        "c:",
        "file:///srv/git/app.git",
        "ftp://host/a/b",
        "https://github.com/",
        "https://github.com",
        "https://github.com/.git",
        "https://github.com/a/../b",
        "https://github.com/a/./b",
        "https://github.com/%E0%A4%A",
        "https://github.com/a%00b/c",
        "https://bad host/a/b",
        "https:///a/b",
        "origin",
        "git@host:",
        long.as_str(),
    ];
    for url in rows {
        assert_eq!(parse_remote_url(url), None, "{url:?}");
    }
}

#[test]
fn never_returns_credentials() {
    let p = parse_remote_url("https://alice:fake-secret-123@github.com/acme/app.git").unwrap();
    let json = serde_json::to_string(&p).unwrap();
    assert!(!json.contains("fake-secret-123"));
    assert!(!json.contains("alice"));
}

#[test]
fn generic_layout_owner_is_everything_before_the_name() {
    let input = |path: &str| RemotePathInput {
        host: "h".into(),
        path: path.into(),
        scheme: RemoteScheme::Https,
    };
    assert_eq!(
        generic_repo_id(&input("group/sub/app")),
        Some(id("h", "group/sub", "app"))
    );
    assert_eq!(generic_repo_id(&input("single")), None);
}

/// TS `{ parseRemotePath }` object: `scm/<owner>/<name>` only.
struct ScmLayout;

impl ProviderFactory for ScmLayout {
    fn id(&self) -> &str {
        "scm"
    }

    fn display_name(&self) -> &str {
        "SCM"
    }

    fn default_hosts(&self) -> &[String] {
        &[]
    }

    fn matches(&self, _host: &str) -> bool {
        false
    }

    fn parse_remote_path(&self, i: &RemotePathInput) -> RemotePathMatch {
        let parts: Vec<&str> = i.path.split('/').collect();
        if parts.first() == Some(&"scm") {
            RemotePathMatch::Repo(id(
                &i.host,
                parts.get(1).copied().unwrap_or_default(),
                parts.get(2).copied().unwrap_or_default(),
            ))
        } else {
            RemotePathMatch::NotARepository
        }
    }

    fn create(&self, _ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        unreachable!("not used")
    }
}

#[test]
fn repo_id_of_remote_uses_the_factory_layout_when_given() {
    let factory = ScmLayout;
    assert_eq!(
        repo_id_of_remote("https://bb/scm/PRJ/app.git", Some(&factory)),
        Some(id("bb", "PRJ", "app"))
    );
    assert_eq!(
        repo_id_of_remote("https://bb/other/app.git", Some(&factory)),
        None
    );
    assert_eq!(
        repo_id_of_remote("https://bb/o/app.git", None),
        Some(id("bb", "o", "app"))
    );
    assert_eq!(repo_id_of_remote("/local/path", None), None);
}

#[test]
fn same_repo_ignores_case_and_ports_repo_full_name_joins() {
    assert!(same_repo(
        &id("Bitbucket.example.com:7999", "PRJ", "App"),
        &id("bitbucket.example.com", "prj", "app")
    ));
    assert!(!same_repo(&id("a", "o", "n"), &id("b", "o", "n")));
    assert!(!same_repo(&id("a", "o", "n"), &id("a", "p", "n")));
    assert_eq!(repo_full_name(&id("a", "g/s", "n")), "g/s/n");
}

proptest! {
    #[test]
    fn every_url_form_of_one_repository_parses_to_the_same_host_name_and_path(
        host in "[a-z][a-z0-9-]{0,10}(\\.[a-z]{2,5}){1,2}",
        segs in prop::collection::vec("[A-Za-z0-9][A-Za-z0-9_-]{0,15}", 2..=4),
        dot_git in any::<bool>(),
    ) {
        let path = segs.join("/");
        let suffix = if dot_git { ".git" } else { "" };
        let forms = [
            format!("https://{host}/{path}{suffix}"),
            format!("https://user:fake-pw@{host}/{path}{suffix}/"),
            format!("ssh://git@{host}/{path}{suffix}"),
            format!("git@{host}:{path}{suffix}"),
            format!("git://{host}/{path}{suffix}"),
        ];
        for f in forms {
            let p = parse_remote_url(&f);
            prop_assert_eq!(p.as_ref().map(|p| p.host.as_str()), Some(host.as_str()));
            prop_assert_eq!(p.as_ref().map(|p| p.path.as_str()), Some(path.as_str()));
        }
    }

    #[test]
    fn never_panics_and_never_returns_userinfo_for_arbitrary_input(
        a in "\\PC{0,200}",
        b in any::<String>().prop_map(|s| s.chars().take(50).collect::<String>()),
    ) {
        for s in [a.clone(), b.clone(), format!("https://{a}"), format!("{a}@{b}:x/y")] {
            if let Some(p) = parse_remote_url(&s) {
                prop_assert!(!p.host.contains('@'));
                prop_assert!(!p.path.is_empty());
                prop_assert!(!p.path.starts_with('/'));
                prop_assert!(!p.path.split('/').any(|s| s == ".."));
            }
        }
    }
}
