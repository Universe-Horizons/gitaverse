//! Port of `remote-path.test.ts`.

use gitaverse_hosting_common::js::encode_uri_component;
use gitaverse_ports::{HostedRepoId, RemotePathInput, RemoteScheme};
use proptest::prelude::*;

use crate::remote_path::{
    is_azure_cloud_host, locate, normalize_host_name, parse_azure_remote_path, project_url,
    repo_api_url, repo_web_url, split_owner, visual_studio_org,
};

fn parse_with(host: &str, path: &str, scheme: RemoteScheme) -> Option<HostedRepoId> {
    parse_azure_remote_path(&RemotePathInput {
        host: host.into(),
        path: path.into(),
        scheme,
    })
}

fn parse(host: &str, path: &str) -> Option<HostedRepoId> {
    parse_with(host, path, RemoteScheme::Https)
}

fn id(host: &str, owner: &str, name: &str) -> Option<HostedRepoId> {
    Some(HostedRepoId {
        host: host.into(),
        owner: owner.into(),
        name: name.into(),
    })
}

#[test]
fn is_azure_cloud_host_recognises_every_spelling() {
    for (host, expected) in [
        ("dev.azure.com", true),
        ("DEV.AZURE.COM", true),
        ("dev.azure.com:443", true),
        ("ssh.dev.azure.com", true),
        ("vs-ssh.visualstudio.com", true),
        ("contoso.visualstudio.com", true),
        ("code.visualstudio.com", false),
        ("marketplace.visualstudio.com", false),
        ("visualstudio.com", false),
        ("github.com", false),
        ("tfs.example.com", false),
        ("evil-dev.azure.com", false),
        ("dev.azure.com.evil.test", false),
    ] {
        assert_eq!(is_azure_cloud_host(host), expected, "{host}");
    }
}

#[test]
fn extracts_the_organisation_of_legacy_hosts_only() {
    assert_eq!(
        visual_studio_org("contoso.visualstudio.com").as_deref(),
        Some("contoso")
    );
    assert_eq!(visual_studio_org("vs-ssh.visualstudio.com"), None);
    assert_eq!(visual_studio_org("dev.azure.com"), None);
}

#[test]
fn normalises_case_and_the_default_port() {
    assert_eq!(normalize_host_name(" Dev.Azure.Com:443 "), "dev.azure.com");
    assert_eq!(normalize_host_name("tfs:8080"), "tfs:8080");
}

#[test]
fn parses_the_https_layout() {
    assert_eq!(
        parse("dev.azure.com", "acme/Web/_git/app"),
        id("dev.azure.com", "acme/Web", "app")
    );
}

#[test]
fn uses_the_repository_name_as_project_when_the_project_segment_is_omitted() {
    assert_eq!(
        parse("dev.azure.com", "acme/_git/app"),
        id("dev.azure.com", "acme/app", "app")
    );
}

#[test]
fn decodes_percent_encoded_project_and_repository_names() {
    assert_eq!(
        parse("dev.azure.com", "acme/My%20Project/_git/my%20repo"),
        id("dev.azure.com", "acme/My Project", "my repo")
    );
}

#[test]
fn parses_the_ssh_layout_and_normalises_its_host() {
    assert_eq!(
        parse_with("ssh.dev.azure.com", "v3/acme/Web/app", RemoteScheme::Ssh),
        id("dev.azure.com", "acme/Web", "app")
    );
    assert_eq!(
        parse_with(
            "vs-ssh.visualstudio.com",
            "v3/acme/Web/app",
            RemoteScheme::Ssh
        ),
        id("dev.azure.com", "acme/Web", "app")
    );
}

#[test]
fn parses_legacy_visualstudio_com_remotes_with_and_without_default_collection() {
    assert_eq!(
        parse("acme.visualstudio.com", "Web/_git/app"),
        id("dev.azure.com", "acme/Web", "app")
    );
    assert_eq!(
        parse("acme.visualstudio.com", "DefaultCollection/Web/_git/app"),
        id("dev.azure.com", "acme/Web", "app")
    );
    assert_eq!(
        parse("acme.visualstudio.com", "_git/app"),
        id("dev.azure.com", "acme/app", "app")
    );
}

#[test]
fn parses_azure_devops_server_layouts_with_a_virtual_directory() {
    assert_eq!(
        parse("tfs.example.com", "tfs/DefaultCollection/Web/_git/app"),
        id("tfs.example.com", "DefaultCollection/Web", "app")
    );
    assert_eq!(
        parse_with(
            "tfs.example.com:8080",
            "DefaultCollection/Web/_git/app",
            RemoteScheme::Http
        ),
        id("tfs.example.com:8080", "DefaultCollection/Web", "app")
    );
    assert_eq!(
        parse("tfs.example.com", "DefaultCollection/_git/app"),
        id("tfs.example.com", "DefaultCollection/app", "app")
    );
}

#[test]
fn rejects_malformed_paths() {
    for (host, path) in [
        ("dev.azure.com", ""),
        ("dev.azure.com", "acme"),
        ("dev.azure.com", "acme/Web"),
        ("dev.azure.com", "acme/Web/_git"),
        ("dev.azure.com", "acme/Web/_git/app/extra"),
        ("dev.azure.com", "_git/app"),
        ("dev.azure.com", "a/b/c/_git/app"),
        ("dev.azure.com", "acme/%E0%A4%A/_git/app"),
        ("dev.azure.com", "acme/../_git/app"),
        ("dev.azure.com", "acme/a%2Fb/_git/app"),
        ("tfs.example.com", "_git/app"),
        ("tfs.example.com", "owner/repo"),
    ] {
        assert_eq!(parse(host, path), None, "{host} {path:?}");
    }
}

#[test]
fn rejects_an_ssh_path_of_the_wrong_shape() {
    assert_eq!(
        parse_with("ssh.dev.azure.com", "v3/acme/Web", RemoteScheme::Ssh),
        None
    );
    assert_eq!(
        parse_with(
            "ssh.dev.azure.com",
            "v3/acme/Web/app/extra",
            RemoteScheme::Ssh
        ),
        None
    );
    assert_eq!(
        parse_with("github.com", "v3/acme/Web/app", RemoteScheme::Ssh),
        None
    );
}

/// `/^[A-Za-z0-9][A-Za-z0-9 _.-]{0,20}[A-Za-z0-9]$/`.
fn name() -> impl Strategy<Value = String> {
    "[A-Za-z0-9][A-Za-z0-9 _.-]{0,20}[A-Za-z0-9]"
}

proptest! {
    #[test]
    fn round_trips_generated_names_through_the_https_layout(org in name(), proj in name(), repo in name()) {
        // An organisation named `v3` reads as the SSH layout (TS too; fast-check never draws it).
        prop_assume!(org != "v3");
        let path = [org.as_str(), proj.as_str(), "_git", repo.as_str()]
            .map(encode_uri_component)
            .join("/");
        prop_assert_eq!(
            parse("dev.azure.com", &path),
            id("dev.azure.com", &format!("{org}/{proj}"), &repo)
        );
        let ssh = ["v3", org.as_str(), proj.as_str(), repo.as_str()]
            .map(encode_uri_component)
            .join("/");
        prop_assert_eq!(
            parse_with("ssh.dev.azure.com", &ssh, RemoteScheme::Ssh),
            id("dev.azure.com", &format!("{org}/{proj}"), &repo)
        );
    }

    #[test]
    fn never_panics_on_arbitrary_paths(
        path in any::<String>(),
        host in prop_oneof![Just("dev.azure.com"), Just("tfs.example.com"), Just("a.visualstudio.com")],
    ) {
        let _ = parse(host, &path);
    }
}

#[test]
fn splits_owners_into_exactly_organisation_and_project() {
    assert_eq!(
        split_owner("acme/Web"),
        Some(("acme".to_owned(), "Web".to_owned()))
    );
    for bad in ["acme", "a/b/c", "", "/Web", "acme/", " /x"] {
        assert_eq!(split_owner(bad), None, "{bad:?}");
    }
}

#[test]
fn builds_api_and_web_urls_with_encoded_segments() {
    let loc = locate(
        &HostedRepoId {
            host: "dev.azure.com".into(),
            owner: "my org/My Project".into(),
            name: "my repo".into(),
        },
        "https://dev.azure.com/",
    )
    .unwrap();
    assert_eq!(
        project_url(&loc),
        "https://dev.azure.com/my%20org/My%20Project"
    );
    assert_eq!(
        repo_api_url(&loc),
        "https://dev.azure.com/my%20org/My%20Project/_apis/git/repositories/my%20repo"
    );
    assert_eq!(
        repo_web_url(&loc),
        "https://dev.azure.com/my%20org/My%20Project/_git/my%20repo"
    );
}

#[test]
fn puts_the_virtual_directory_of_a_server_in_front_of_the_collection() {
    let loc = locate(
        &HostedRepoId {
            host: "tfs.example.com".into(),
            owner: "DefaultCollection/Web".into(),
            name: "app".into(),
        },
        "https://tfs.example.com/tfs",
    )
    .unwrap();
    assert_eq!(
        loc.collection_url,
        "https://tfs.example.com/tfs/DefaultCollection"
    );
}

#[test]
fn refuses_owners_that_are_not_organisation_project() {
    let at = |owner: &str, name: &str| {
        locate(
            &HostedRepoId {
                host: "dev.azure.com".into(),
                owner: owner.into(),
                name: name.into(),
            },
            "https://dev.azure.com",
        )
    };
    assert_eq!(at("acme", "app"), None);
    assert_eq!(at("acme/Web", " "), None);
}
