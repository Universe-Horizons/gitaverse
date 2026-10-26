//! Port of `ci.test.ts`: CI status (commit statuses and builds) and pull request templates.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use gitaverse_kernel::CancellationToken;
use gitaverse_ports::{HostedCiState, HostedPrTemplate, HostingProviderPort};
use gitaverse_testing::FakeHttpResponse;
use smol::block_on;
use support::fake_azure::{FakeBuild, FakeStatus};
use support::{code, make_harness, must, none, repo, sha, with_cancel};

fn build(source: &str, result: Option<&str>, definition: &str, number: &str) -> FakeBuild {
    FakeBuild {
        source_version: source.into(),
        status: "completed".into(),
        result: result.map(str::to_owned),
        definition: definition.into(),
        number: number.into(),
    }
}

fn template(name: &str, body: &str) -> HostedPrTemplate {
    HostedPrTemplate {
        name: name.into(),
        body: body.into(),
    }
}

#[test]
fn combines_commit_statuses_and_builds_of_the_commit() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.statuses
                .push(FakeStatus::new("succeeded", Some("ci"), "lint"));
            s.builds.push(build(&sha(2), Some("succeeded"), "CI", "1"));
            s.builds.push(build(&sha(9), Some("failed"), "Other", "2"));
        }
        let ci = must(h.provider.ci_status(&repo(), &sha(2), &none()).await);
        assert_eq!(ci.state, HostedCiState::Success);
        let names: Vec<&str> = ci.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["ci/unit", "ci/lint", "build/CI"]);
        assert_eq!(
            ci.url.as_deref(),
            Some(format!("https://dev.azure.com/acme/Web/_git/app/commit/{}", sha(2)).as_str())
        );
        assert_eq!(ci.sha, sha(2));
    });
}

#[test]
fn resolves_branches_and_tags_through_the_refs_api() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            must(h.provider.ci_status(&repo(), "feature", &none()).await).sha,
            sha(2)
        );
        assert_eq!(
            must(
                h.provider
                    .ci_status(&repo(), "refs/heads/main", &none())
                    .await
            )
            .sha,
            sha(1)
        );
        h.azure.state().refs.set("refs/tags/v1", &sha(2));
        assert_eq!(
            must(h.provider.ci_status(&repo(), "v1", &none()).await).sha,
            sha(2)
        );
        let first = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.path.ends_with("/refs"))
            .unwrap();
        assert_eq!(first.q("filter"), Some("heads/feature"));
    });
}

#[test]
fn prefers_a_branch_over_a_tag_of_the_same_name_and_does_not_match_prefixes() {
    block_on(async {
        let h = make_harness();
        h.azure.state().refs.set("refs/tags/feature", &sha(1));
        assert_eq!(
            must(h.provider.ci_status(&repo(), "feature", &none()).await).sha,
            sha(2)
        );
        assert_eq!(
            code(&h.provider.ci_status(&repo(), "feat", &none()).await),
            "NotFound"
        );
    });
}

#[test]
fn reports_unknown_refs_and_short_hashes_that_are_not_refs_as_not_found() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            code(&h.provider.ci_status(&repo(), "nope", &none()).await),
            "NotFound"
        );
        assert_eq!(
            code(&h.provider.ci_status(&repo(), "abc1234", &none()).await),
            "NotFound"
        );
    });
}

#[test]
fn uses_only_the_newest_status_per_context() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |_, p| p.ends_with("/statuses"),
            200,
            r#"{"value":[
                {"state":"failed","context":{"genre":"ci","name":"unit"}},
                {"state":"succeeded","context":{"genre":"ci","name":"unit"}},
                {"state":"notApplicable","context":{"name":"skip"}}
            ]}"#,
            true,
        );
        let ci = must(h.provider.ci_status(&repo(), &sha(2), &none()).await);
        assert_eq!(ci.checks.len(), 1);
        assert_eq!(ci.state, HostedCiState::Failure);
    });
}

#[test]
fn is_none_when_nothing_reported_and_states_rank_failure_over_pending_over_success() {
    block_on(async {
        let h = make_harness();
        h.azure.state().statuses.clear();
        let ci = must(h.provider.ci_status(&repo(), &sha(2), &none()).await);
        assert_eq!(ci.state, HostedCiState::None);
        assert!(ci.checks.is_empty());
        h.azure.state().statuses.extend([
            FakeStatus::new("succeeded", None, "a"),
            FakeStatus::new("pending", None, "b"),
        ]);
        assert_eq!(
            must(h.provider.ci_status(&repo(), &sha(2), &none()).await).state,
            HostedCiState::Pending
        );
        h.azure
            .state()
            .builds
            .push(build(&sha(2), Some("failed"), "CI", "1"));
        assert_eq!(
            must(h.provider.ci_status(&repo(), &sha(2), &none()).await).state,
            HostedCiState::Failure
        );
    });
}

#[test]
fn still_reports_statuses_when_builds_cannot_be_read_but_fails_when_statuses_cannot() {
    block_on(async {
        let h = make_harness();
        let _guard = h.logger.install();
        h.azure.inject_status(
            |_, p| p.ends_with("/builds"),
            403,
            r#"{"message":"no build scope"}"#,
            true,
        );
        assert_eq!(
            must(h.provider.ci_status(&repo(), &sha(2), &none()).await)
                .checks
                .len(),
            1
        );
        assert_eq!(h.logger.find("azure.ci.builds.skipped").len(), 1);
        let e = make_harness();
        e.azure.inject_status(
            |_, p| p.ends_with("/statuses"),
            403,
            r#"{"message":"denied"}"#,
            true,
        );
        assert_eq!(
            code(&e.provider.ci_status(&repo(), &sha(2), &none()).await),
            "AuthFailed"
        );
    });
}

#[test]
fn keeps_cancellation_during_the_build_lookup() {
    block_on(async {
        let h = make_harness();
        let cancel = CancellationToken::new();
        let during = cancel.clone();
        h.azure.inject(
            |_, p| p.ends_with("/builds"),
            move || {
                during.cancel();
                None::<FakeHttpResponse>
            },
            true,
        );
        assert_eq!(
            code(
                &h.provider
                    .ci_status(&repo(), &sha(2), &with_cancel(&cancel))
                    .await
            ),
            "Cancelled"
        );
    });
}

#[test]
fn lower_cases_hashes() {
    block_on(async {
        let h = make_harness();
        must(
            h.provider
                .ci_status(&repo(), &sha(2).to_uppercase(), &none())
                .await,
        );
        let wanted = format!("/commits/{}/statuses", sha(2));
        assert!(h.azure.log().iter().any(|l| l.path.contains(&wanted)));
    });
}

#[test]
fn returns_the_first_template_location_as_default() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            must(h.provider.templates(&repo(), &none()).await),
            [template("default", "## Summary\n")]
        );
    });
}

#[test]
fn returns_an_empty_list_when_there_are_none() {
    block_on(async {
        let h = make_harness();
        h.azure.state().templates.clear();
        assert!(must(h.provider.templates(&repo(), &none()).await).is_empty());
    });
}

#[test]
fn adds_named_templates_from_the_template_folder_default_md_becomes_the_default() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.templates.clear();
            s.templates
                .set("/.azuredevops/pull_request_template/default.md", "DEFAULT");
            s.templates
                .set("/.azuredevops/pull_request_template/hotfix.md", "HOTFIX");
            s.templates
                .set("/.azuredevops/pull_request_template/Feature.MD", "FEATURE");
            s.templates
                .set("/.azuredevops/pull_request_template/notes.txt", "ignored");
        }
        let t = must(h.provider.templates(&repo(), &none()).await);
        let names: Vec<&str> = t.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["default", "Feature.MD", "hotfix.md"]);
        assert_eq!(t[0].body, "DEFAULT");
    });
}

#[test]
fn finds_templates_case_insensitively_in_the_other_conventional_places() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.templates.clear();
            s.templates.set("/docs/Pull_Request_Template.md", "DOCS");
        }
        assert_eq!(
            must(h.provider.templates(&repo(), &none()).await),
            [template("default", "DOCS")]
        );
    });
}

#[test]
fn keeps_the_file_path_as_the_name_of_further_templates_and_caps_the_list() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.templates.clear();
            for i in 0..40 {
                s.templates.set(
                    &format!("/.azuredevops/pull_request_template/t{i:02}.md"),
                    &format!("T{i}"),
                );
            }
        }
        assert_eq!(must(h.provider.templates(&repo(), &none()).await).len(), 20);
    });
}

#[test]
fn skips_oversized_templates_but_fails_on_access_errors() {
    block_on(async {
        let h = make_harness();
        h.azure.state().templates.set(
            "/.azuredevops/pull_request_template.md",
            &"x".repeat(256 * 1024 + 1),
        );
        assert!(must(h.provider.templates(&repo(), &none()).await).is_empty());
        let e = make_harness();
        e.azure.inject_status(
            |_, p| p.ends_with("/items"),
            401,
            r#"{"message":"no"}"#,
            true,
        );
        assert_eq!(
            code(&e.provider.templates(&repo(), &none()).await),
            "AuthFailed"
        );
    });
}

#[test]
fn requests_plain_text_from_the_default_branch() {
    block_on(async {
        let h = make_harness();
        must(h.provider.templates(&repo(), &none()).await);
        let first = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.path.ends_with("/items"))
            .unwrap();
        assert_eq!(first.header("accept"), Some("text/plain"));
        assert_eq!(first.q("$format"), Some("text"));
        assert!(!first.has("versionDescriptor.version"));
    });
}
