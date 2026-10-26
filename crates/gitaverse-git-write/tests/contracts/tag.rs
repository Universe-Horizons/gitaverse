//! Contract of `TagPort` (ADR-0003 layer C; port of `tag.contract.ts`).

use gitaverse_domain::RefObjectType;
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{SignMode, TagCreateOptions, TagPort};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{WriteSubject, expect_err, git, o, r, ref_value, rev, unwrap};

/// The subject of every case.
pub type Subject = WriteSubject<dyn TagPort>;
type Make = ContractMake<Subject>;

fn tag(name: &str) -> TagCreateOptions {
    TagCreateOptions {
        name: r(name),
        target: None,
        message: None,
        sign: SignMode::Default,
        force: false,
    }
}

pub async fn creates_a_lightweight_tag_at_head_or_a_target(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let t = unwrap(s.port.create(&s.info, &tag("refs/tags/v1"), &o()).await);
    assert_eq!(t.name.as_str(), "refs/tags/v1");
    assert_eq!(t.oid.as_str(), repo.oid("c"));
    assert_eq!(t.object_type, RefObjectType::Commit);
    let t2 = unwrap(
        s.port
            .create(
                &s.info,
                &TagCreateOptions {
                    target: Some(rev(repo.oid("a"))),
                    ..tag("refs/tags/v0")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(t2.oid.as_str(), repo.oid("a"));
}

pub async fn creates_an_annotated_tag_keeping_the_message_as_given(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let message = "Release ünïcødé\n\n#1 is not a comment\n";
    let t = unwrap(
        s.port
            .create(
                &s.info,
                &TagCreateOptions {
                    message: Some(message.to_owned()),
                    sign: SignMode::NoSign,
                    ..tag("refs/tags/v2")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(t.object_type, RefObjectType::Tag);
    assert_eq!(
        t.peeled.as_ref().map(gitaverse_domain::Oid::as_str),
        Some(repo.oid("c"))
    );
    assert_eq!(
        t.annotation.as_ref().map(|a| a.subject.as_str()),
        Some("Release ünïcødé")
    );
    assert_eq!(
        git(repo, &["tag", "-l", "--format=%(contents)", "v2"]),
        message.trim_end()
    );
}

pub async fn refuses_an_existing_tag_unless_force_moving_it(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    unwrap(s.port.create(&s.info, &tag("refs/tags/v1"), &o()).await);
    let at_a = TagCreateOptions {
        target: Some(rev(repo.oid("a"))),
        ..tag("refs/tags/v1")
    };
    expect_err(
        s.port.create(&s.info, &at_a, &o()).await,
        ErrorCode::PreconditionFailed,
    );
    let moved = unwrap(
        s.port
            .create(
                &s.info,
                &TagCreateOptions {
                    force: true,
                    ..at_a
                },
                &o(),
            )
            .await,
    );
    assert_eq!(moved.oid.as_str(), repo.oid("a"));
}

pub async fn deletes_a_tag_not_found_for_a_missing_one_invalid_argument_outside_refs_tags(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    unwrap(
        s.port
            .create(
                &s.info,
                &TagCreateOptions {
                    message: Some("x".to_owned()),
                    ..tag("refs/tags/gone")
                },
                &o(),
            )
            .await,
    );
    unwrap(s.port.delete(&s.info, &r("refs/tags/gone"), &o()).await);
    assert_eq!(ref_value(&s.repo.repo, "refs/tags/gone"), None);
    expect_err(
        s.port.delete(&s.info, &r("refs/tags/gone"), &o()).await,
        ErrorCode::NotFound,
    );
    expect_err(
        s.port.delete(&s.info, &r("refs/heads/main"), &o()).await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port.create(&s.info, &tag("refs/heads/x"), &o()).await,
        ErrorCode::InvalidArgument,
    );
}

pub async fn works_in_a_bare_repository(make: &Make) {
    let s = make.make(S::Bare).await;
    let t = unwrap(
        s.port
            .create(
                &s.info,
                &TagCreateOptions {
                    target: Some(rev("feature")),
                    ..tag("refs/tags/bare-tag")
                },
                &o(),
            )
            .await,
    );
    assert_eq!(t.oid.as_str(), git(&s.repo.repo, &["rev-parse", "feature"]));
}

/// Binds the suite: one `#[test]` per case.
macro_rules! tag_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::tag, $make;
            creates_a_lightweight_tag_at_head_or_a_target,
            creates_an_annotated_tag_keeping_the_message_as_given,
            refuses_an_existing_tag_unless_force_moving_it,
            deletes_a_tag_not_found_for_a_missing_one_invalid_argument_outside_refs_tags,
            works_in_a_bare_repository,
        );
    };
}
