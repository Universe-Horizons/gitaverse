//! Port of `remote/remote-config.test.ts`: `RemoteService` (add, remove, rename, set URL, list,
//! ls-remote) and the remote management handlers' undo/redo over the unit-test world.

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_remote::{
    LsRemoteRequest, PreviousUrl, RemoteAddRequest, RemoteRemoveResult, RemoteServices,
    RemoteSetUrlResult,
};
use gitaverse_domain::{ConfigEntry, ConfigScope};
use gitaverse_kernel::{CallOptions, DetailValue, ErrorCode, Result};
use gitaverse_ports::{LsRemoteOptions, Remote, RemoteRef};
use support::world::{
    CallArgs, FakeAskpass, RemoteWorld, ServicesOptions, WorldHarness, services_of, world_harness,
};
use support::{block, code_of, value};

struct T {
    h: WorldHarness,
    s: RemoteServices,
}

fn setup() -> T {
    block(async {
        let h = world_harness(RemoteWorld::new()).await;
        let s = services_of(&h, ServicesOptions::default());
        T { h, s }
    })
}

impl Drop for T {
    fn drop(&mut self) {
        self.s.dispose();
        block(self.h.dispose());
    }
}

fn ro() -> RunOptions {
    RunOptions::default()
}

impl T {
    fn add(&self, name: &str, url: &str) -> Result<CommandResult<Remote>> {
        self.add_req(&RemoteAddRequest {
            name: name.to_owned(),
            url: url.to_owned(),
            no_tags: None,
        })
    }

    fn add_req(&self, req: &RemoteAddRequest) -> Result<CommandResult<Remote>> {
        block(self.s.remotes.add(&self.h.session, req, &ro()))
    }

    fn remove(&self, name: &str) -> Result<CommandResult<RemoteRemoveResult>> {
        block(self.s.remotes.remove(&self.h.session, name, &ro()))
    }

    fn rename(&self, from: &str, to: &str) -> Result<CommandResult<Remote>> {
        block(self.s.remotes.rename(&self.h.session, from, to, &ro()))
    }

    fn set_url(
        &self,
        name: &str,
        url: &str,
        push: bool,
    ) -> Result<CommandResult<RemoteSetUrlResult>> {
        block(
            self.s
                .remotes
                .set_url(&self.h.session, name, url, push, &ro()),
        )
    }

    fn undo(&self) -> Result<CommandResult<gitaverse_app_commands::JournalEntry>> {
        block(self.h.undo())
    }

    fn redo(&self) -> Result<CommandResult<gitaverse_app_commands::JournalEntry>> {
        block(self.h.redo())
    }

    fn url_of(&self, name: &str) -> Option<String> {
        self.h.world.remote(name).map(|r| r.url)
    }
}

// --- RemoteService.add -----------------------------------------------------------------------------

#[test]
fn adds_a_remote_as_an_undoable_command_and_redoes_it() {
    let t = setup();
    let r = value(t.add("upstream", "https://example.test/u.git"));
    assert_eq!(r.value.name, "upstream");
    assert_eq!(
        r.value.fetch_url.as_deref(),
        Some("https://example.test/u.git")
    );
    assert!(r.journal_entry_id.is_some());
    assert!(t.h.world.has_remote("upstream"));
    value(t.undo());
    assert!(!t.h.world.has_remote("upstream"));
    value(t.redo());
    assert_eq!(
        t.url_of("upstream").as_deref(),
        Some("https://example.test/u.git")
    );
}

#[test]
fn records_no_tags() {
    let t = setup();
    value(t.add_req(&RemoteAddRequest {
        name: "u".to_owned(),
        url: "https://example.test/u.git".to_owned(),
        no_tags: Some(true),
    }));
    assert_eq!(
        t.h.world.get_config("remote.u.tagopt").as_deref(),
        Some("--no-tags")
    );
}

#[test]
fn refuses_an_existing_name_precondition_failed_already_exists_before_running() {
    let t = setup();
    let e = t.add("origin", "https://example.test/x.git").unwrap_err();
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        e.details().get("reason").and_then(DetailValue::as_str),
        Some("alreadyExists")
    );
    assert!(t.h.world.calls_of("add").is_empty());
}

#[test]
fn refuses_invalid_remote_names_invalid_argument() {
    let t = setup();
    let long = "a".repeat(256);
    for name in [
        "",
        "-x",
        "a/b",
        "a b",
        ".",
        "..",
        "a..b",
        "x\u{0}",
        "tab\tname",
        long.as_str(),
    ] {
        assert_eq!(
            code_of(t.add(name, "https://example.test/x.git")),
            ErrorCode::InvalidArgument,
            "{name:?}"
        );
    }
}

#[test]
fn refuses_invalid_urls() {
    let t = setup();
    for url in ["", "-upload-pack=evil", "https://x.test/\nrepo"] {
        assert_eq!(
            code_of(t.add("x", url)),
            ErrorCode::InvalidArgument,
            "{url:?}"
        );
    }
}

#[test]
fn accepts_unicode_remote_names() {
    let t = setup();
    value(t.add("café", "https://example.test/c.git"));
    assert!(t.h.world.has_remote("café"));
}

#[test]
fn undo_accepts_a_remote_already_removed_refuses_one_whose_url_changed() {
    let t = setup();
    value(t.add("u", "https://example.test/u.git"));
    t.h.world.delete_remote("u");
    value(t.undo());
    value(t.redo());
    t.h.world.update_remote("u", |r| {
        "https://example.test/other.git".clone_into(&mut r.url);
    });
    assert_eq!(code_of(t.undo()), ErrorCode::UndoConflict);
}

#[test]
fn redo_accepts_an_identical_remote_and_refuses_a_different_one() {
    let t = setup();
    value(t.add("u", "https://example.test/u.git"));
    value(t.undo());
    t.h.world
        .add_remote("u", Some("https://example.test/u.git"));
    value(t.redo());
    value(t.undo());
    t.h.world
        .add_remote("u", Some("https://example.test/other.git"));
    assert_eq!(code_of(t.redo()), ErrorCode::UndoConflict);
}

#[test]
fn reports_port_failures() {
    let t = setup();
    t.h.world.fail_next("add", ErrorCode::Io);
    assert_eq!(
        code_of(t.add("u", "https://example.test/u.git")),
        ErrorCode::Io
    );
    t.h.world.fail_next("list", ErrorCode::Io);
    assert_eq!(
        code_of(t.add("u", "https://example.test/u.git")),
        ErrorCode::Io
    );
}

// --- RemoteService.remove --------------------------------------------------------------------------

#[test]
fn removes_the_remote_with_its_tracking_refs_undo_restores_refs_urls_refspec_and_upstreams() {
    let t = setup();
    let base = t.h.world.tracked();
    let local = t.h.world.local();
    local.set_ref("refs/remotes/origin/feature", &base);
    t.h.world.update_remote("origin", |r| {
        r.push_urls.push("https://example.test/push.git".to_owned());
        r.fetch = vec!["+refs/heads/main:refs/remotes/origin/main".to_owned()];
    });
    t.h.world.set_config("remote.origin.tagopt", "--no-tags");
    let r = value(t.remove("origin"));
    let mut refs: Vec<&str> = r.value.refs.iter().map(|x| x.ref_name.as_str()).collect();
    refs.sort_unstable();
    assert_eq!(
        refs,
        ["refs/remotes/origin/feature", "refs/remotes/origin/main"]
    );
    assert_eq!(r.value.upstreams.len(), 1);
    assert_eq!(r.value.upstreams[0].branch, "refs/heads/main");
    assert_eq!(r.value.upstreams[0].upstream, "refs/remotes/origin/main");
    assert!(r.value.no_tags);
    assert!(!t.h.world.has_remote("origin"));
    assert!(!local.has_ref("refs/remotes/origin/main"));
    assert_eq!(t.h.world.upstream_count(), 0);

    value(t.undo());
    let origin = t.h.world.remote("origin").unwrap();
    assert_eq!(origin.url, "https://example.test/origin.git");
    assert_eq!(origin.push_urls, ["https://example.test/push.git"]);
    assert_eq!(
        t.h.world.get_config("remote.origin.fetch").as_deref(),
        Some("+refs/heads/main:refs/remotes/origin/main")
    );
    assert_eq!(
        t.h.world.get_config("remote.origin.tagopt").as_deref(),
        Some("--no-tags")
    );
    assert_eq!(
        local.ref_oid("refs/remotes/origin/main"),
        Some(base.clone())
    );
    assert_eq!(local.ref_oid("refs/remotes/origin/feature"), Some(base));
    let up = t.h.world.upstream("refs/heads/main").unwrap();
    assert_eq!(up.remote, "origin");
    assert_eq!(up.merge, "refs/heads/main");

    value(t.redo());
    assert!(!t.h.world.has_remote("origin"));
}

#[test]
fn undo_restores_the_configured_push_url_never_its_redacted_display_form() {
    let t = setup();
    t.h.world.update_remote("origin", |r| {
        r.push_urls
            .push("https://example.test/[REDACTED]/push.git".to_owned());
    });
    t.h.world.set_config(
        "remote.origin.pushurl",
        "https://example.test/team/push.git",
    );
    let r = value(t.remove("origin"));
    assert_eq!(
        r.value.push_url.as_deref(),
        Some("https://example.test/team/push.git")
    );
    value(t.undo());
    assert_eq!(
        t.h.world.remote("origin").unwrap().push_urls,
        ["https://example.test/team/push.git"]
    );
}

#[test]
fn undo_never_writes_a_redacted_push_url_back() {
    let t = setup();
    t.h.world.update_remote("origin", |r| {
        r.push_urls
            .push("https://example.test/[REDACTED]/push.git".to_owned());
    });
    value(t.remove("origin"));
    value(t.undo());
    assert!(t.h.world.remote("origin").unwrap().push_urls.is_empty());
}

#[test]
fn refuses_an_unknown_remote_not_found() {
    let t = setup();
    assert_eq!(code_of(t.remove("nope")), ErrorCode::NotFound);
}

#[test]
fn never_journals_a_url_with_credentials_undo_then_refuses() {
    let t = setup();
    let url = "https://user:fake-secret@example.test/o.git";
    t.h.world
        .update_remote("origin", |r| url.clone_into(&mut r.url));
    t.h.world.set_config("remote.origin.url", url);
    let r = value(t.remove("origin"));
    assert!(r.value.url.is_none());
    let entries = block(t.h.entries());
    assert!(
        !serde_json::to_string(&entries)
            .unwrap()
            .contains("fake-secret")
    );
    assert_eq!(code_of(t.undo()), ErrorCode::PreconditionFailed);
    assert!(!t.h.world.has_remote("origin"));
}

#[test]
fn skips_upstreams_of_branches_deleted_since_and_accepts_an_already_restored_remote() {
    let t = setup();
    t.h.world.tracked();
    value(t.remove("origin"));
    t.h.world.local().delete_ref("refs/heads/main");
    value(t.undo());
    assert_eq!(t.h.world.upstream_count(), 0);
    value(t.redo());
    t.h.world.add_remote("origin", None);
    value(t.undo());
}

#[test]
fn undo_refuses_a_remote_of_the_same_name_that_points_elsewhere() {
    let t = setup();
    value(t.remove("origin"));
    t.h.world
        .add_remote("origin", Some("https://example.test/elsewhere.git"));
    assert_eq!(code_of(t.undo()), ErrorCode::UndoConflict);
}

#[test]
fn a_failure_while_restoring_removes_the_half_restored_remote_again() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.update_remote("origin", |r| {
        r.push_urls.push("https://example.test/push.git".to_owned());
    });
    value(t.remove("origin"));
    t.h.world.fail_next("setUrl", ErrorCode::Io);
    assert_eq!(code_of(t.undo()), ErrorCode::Io);
    assert!(!t.h.world.has_remote("origin"));
    assert!(!t.h.world.local().has_ref("refs/remotes/origin/main"));
    value(t.undo());
    assert!(t.h.world.has_remote("origin"));
}

#[test]
fn restore_failures_of_config_refs_and_upstreams_are_reported_and_rolled_back() {
    let t = setup();
    t.h.world.tracked();
    t.h.world.update_remote("origin", |r| {
        r.fetch = vec!["+refs/heads/x:refs/remotes/origin/x".to_owned()];
    });
    value(t.remove("origin"));
    t.h.world.fail_next("config.set", ErrorCode::Io);
    assert_eq!(code_of(t.undo()), ErrorCode::Io);
    t.h.world
        .local()
        .fail_next("refUpdate.update", ErrorCode::Io);
    assert_eq!(code_of(t.undo()), ErrorCode::Io);
    t.h.world.fail_next("branch.setUpstream", ErrorCode::Io);
    assert_eq!(code_of(t.undo()), ErrorCode::Io);
    assert!(!t.h.world.has_remote("origin"));
    value(t.undo());
}

#[test]
fn redo_refuses_when_the_remote_was_changed_after_the_undo() {
    let t = setup();
    value(t.remove("origin"));
    value(t.undo());
    t.h.world.update_remote("origin", |r| {
        "https://example.test/changed.git".clone_into(&mut r.url);
    });
    assert_eq!(code_of(t.redo()), ErrorCode::UndoConflict);
}

#[test]
fn redo_accepts_a_remote_already_gone() {
    let t = setup();
    value(t.remove("origin"));
    value(t.undo());
    t.h.world.delete_remote("origin");
    value(t.redo());
}

// --- RemoteService.rename --------------------------------------------------------------------------

#[test]
fn renames_the_remote_and_its_refs_undo_and_redo_move_them_back_and_forth() {
    let t = setup();
    t.h.world.tracked();
    value(t.rename("origin", "upstream"));
    assert!(t.h.world.local().has_ref("refs/remotes/upstream/main"));
    value(t.undo());
    assert!(t.h.world.has_remote("origin"));
    assert!(t.h.world.local().has_ref("refs/remotes/origin/main"));
    value(t.redo());
    assert!(t.h.world.has_remote("upstream"));
}

#[test]
fn refuses_an_unknown_source_an_existing_target_and_the_same_name() {
    let t = setup();
    assert_eq!(code_of(t.rename("nope", "x")), ErrorCode::NotFound);
    t.h.world.add_remote("other", None);
    assert_eq!(
        code_of(t.rename("origin", "other")),
        ErrorCode::PreconditionFailed
    );
    assert_eq!(
        code_of(t.rename("origin", "origin")),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn undo_is_idempotent_and_refuses_when_both_names_exist() {
    let t = setup();
    value(t.rename("origin", "upstream"));
    t.h.world.move_remote("upstream", "origin");
    value(t.undo());
    value(t.redo());
    t.h.world.add_remote("origin", None);
    assert_eq!(code_of(t.undo()), ErrorCode::UndoConflict);
}

#[test]
fn redo_refuses_when_both_names_exist_and_accepts_an_already_renamed_remote() {
    let t = setup();
    value(t.rename("origin", "upstream"));
    value(t.undo());
    t.h.world.add_remote("upstream", None);
    assert_eq!(code_of(t.redo()), ErrorCode::UndoConflict);
    t.h.world.delete_remote("origin");
    value(t.redo());
}

// --- RemoteService.setUrl --------------------------------------------------------------------------

#[test]
fn changes_the_fetch_url_undo_restores_it() {
    let t = setup();
    let r = value(t.set_url("origin", "https://example.test/new.git", false));
    assert_eq!(
        r.value.previous,
        PreviousUrl::Url("https://example.test/origin.git".to_owned())
    );
    assert_eq!(
        t.url_of("origin").as_deref(),
        Some("https://example.test/new.git")
    );
    value(t.undo());
    assert_eq!(
        t.url_of("origin").as_deref(),
        Some("https://example.test/origin.git")
    );
    value(t.redo());
    assert_eq!(
        t.url_of("origin").as_deref(),
        Some("https://example.test/new.git")
    );
}

#[test]
fn sets_a_first_push_url_undo_unsets_it() {
    let t = setup();
    let r = value(t.set_url("origin", "git@example.test:o.git", true));
    assert_eq!(r.value.previous, PreviousUrl::Unset);
    assert_eq!(
        serde_json::to_value(&r.value).unwrap()["previous"],
        serde_json::Value::Null
    );
    assert_eq!(
        t.h.world.get_config("remote.origin.pushurl").as_deref(),
        Some("git@example.test:o.git")
    );
    value(t.undo());
    assert_eq!(t.h.world.get_config("remote.origin.pushurl"), None);
    value(t.redo());
    assert_eq!(
        t.h.world.get_config("remote.origin.pushurl").as_deref(),
        Some("git@example.test:o.git")
    );
}

#[test]
fn undo_is_idempotent_and_refuses_a_url_changed_by_someone_else() {
    let t = setup();
    value(t.set_url("origin", "https://example.test/new.git", false));
    t.h.world
        .set_config("remote.origin.url", "https://example.test/origin.git");
    value(t.undo());
    value(t.redo());
    t.h.world
        .set_config("remote.origin.url", "https://example.test/third.git");
    assert_eq!(code_of(t.undo()), ErrorCode::UndoConflict);
}

#[test]
fn redo_refuses_when_the_url_changed_after_the_undo() {
    let t = setup();
    value(t.set_url("origin", "https://example.test/new.git", false));
    value(t.undo());
    t.h.world
        .set_config("remote.origin.url", "https://example.test/third.git");
    assert_eq!(code_of(t.redo()), ErrorCode::UndoConflict);
}

#[test]
fn never_journals_a_previous_url_with_credentials_undo_refuses() {
    let t = setup();
    t.h.world
        .set_config("remote.origin.url", "https://u:fake-pw@example.test/o.git");
    let r = value(t.set_url("origin", "https://example.test/new.git", false));
    assert_eq!(r.value.previous, PreviousUrl::Unrecorded);
    assert!(
        serde_json::to_value(&r.value)
            .unwrap()
            .get("previous")
            .is_none()
    );
    let entries = block(t.h.entries());
    assert!(!serde_json::to_string(&entries).unwrap().contains("fake-pw"));
    assert_eq!(code_of(t.undo()), ErrorCode::PreconditionFailed);
}

#[test]
fn refuses_an_unknown_remote() {
    let t = setup();
    assert_eq!(
        code_of(t.set_url("nope", "https://x.test/a.git", false)),
        ErrorCode::NotFound
    );
}

#[test]
fn ignores_configuration_of_other_scopes_and_remotes_when_reading_the_previous_url() {
    let t = setup();
    let entry = |key: &str, value: &str, scope: ConfigScope, origin: &str| ConfigEntry {
        key: key.to_owned(),
        value: value.to_owned(),
        scope,
        origin: origin.to_owned(),
    };
    t.h.world.prepend_config(vec![
        entry(
            "remote.origin.url",
            "https://global.test/x.git",
            ConfigScope::Global,
            "g",
        ),
        entry(
            "remote.originx.url",
            "https://other.test/x.git",
            ConfigScope::Local,
            "l",
        ),
        entry("core.bare", "false", ConfigScope::Local, "l"),
    ]);
    let r = value(t.set_url("origin", "https://example.test/new.git", false));
    assert_eq!(
        r.value.previous,
        PreviousUrl::Url("https://example.test/origin.git".to_owned())
    );
}

#[test]
fn reports_set_url_failures() {
    let t = setup();
    t.h.world.fail_next("setUrl", ErrorCode::Io);
    assert_eq!(
        code_of(t.set_url("origin", "https://x.test/a.git", false)),
        ErrorCode::Io
    );
}

// --- RemoteService.list / lsRemote -----------------------------------------------------------------

#[test]
fn lists_remotes() {
    let t = setup();
    t.h.world.add_remote("second", None);
    let names: Vec<String> = value(block(
        t.s.remotes.list(&t.h.session, &CallOptions::default()),
    ))
    .into_iter()
    .map(|r| r.name)
    .collect();
    assert_eq!(names, ["origin", "second"]);
}

#[test]
fn lists_a_remote_by_name_or_url_with_an_askpass_session_and_options() {
    let h = block(world_harness(RemoteWorld::new()));
    let askpass = FakeAskpass::new();
    let s = services_of(
        &h,
        ServicesOptions {
            askpass: Some(Arc::new(askpass.clone())),
            ..ServicesOptions::default()
        },
    );
    let c = h.world.tracked();
    let r = value(block(s.remotes.ls_remote(
        Some(&h.session),
        "origin",
        &LsRemoteRequest {
            heads: Some(true),
            tags: Some(false),
            patterns: Some(vec!["main".to_owned()]),
        },
        &CallOptions::default(),
    )));
    assert_eq!(
        r.refs,
        vec![RemoteRef {
            name: "refs/heads/main".to_owned(),
            oid: c,
            peeled: None,
            symref: None,
        }]
    );
    let call = h.world.calls_of("lsRemote").remove(0);
    assert_eq!(
        call.args,
        CallArgs::LsRemote(
            "origin".to_owned(),
            LsRemoteOptions {
                heads: true,
                tags: false,
                patterns: vec!["main".to_owned()],
            }
        )
    );
    assert!(call.options.unwrap().askpass_env.is_some());
    assert_eq!(askpass.released(), 1);
    value(block(s.remotes.ls_remote(
        None,
        "https://example.test/x.git",
        &LsRemoteRequest::default(),
        &CallOptions::default(),
    )));
    h.world.fail_next("lsRemote", ErrorCode::AuthFailed);
    assert_eq!(
        code_of(block(s.remotes.ls_remote(
            None,
            "https://example.test/x.git",
            &LsRemoteRequest::default(),
            &CallOptions::default(),
        ))),
        ErrorCode::AuthFailed
    );
    s.dispose();
    block(h.dispose());
}
