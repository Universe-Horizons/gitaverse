//! The overlays in the desktop app, with real repositories behind the fake bridge: the
//! `AppReal.test.tsx` cases this crate owns (`PARITY.md`), plus the credential dialog's other
//! answers.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ui_model::demo::lane;
use gitaverse_ui_model::test_support::{FakeBridge, oid};
use gitaverse_ui_model::{
    ContextMenu, CredentialAnswer, CredentialKind, CredentialPrompt, Modal, Remember, RepoOp,
    TabKind,
};
use gitaverse_ui_overlays::dialog_title;
use gitaverse_ui_overlays::menus::context_entries;
use gitaverse_ui_overlays::screens::{shown_rows, start_rows};
use gpui::TestAppContext;

use support::{Win, open};

const SHOP: &str = "/home/ana/code/shop";

fn real(cx: &mut TestAppContext) -> Win<'_> {
    open(cx, Some(FakeBridge::new()))
}

fn open_shop(w: &mut Win<'_>) {
    w.click(&format!("repo-row-{SHOP}"));
}

fn answers(w: &Win<'_>) -> Vec<(String, CredentialAnswer)> {
    w.bridge.as_ref().unwrap().lock().credential_answers.clone()
}

fn prompt(kind: CredentialKind, prompt: &str) -> CredentialPrompt {
    CredentialPrompt {
        request_id: "q1".to_owned(),
        kind,
        prompt: prompt.to_owned(),
        host: None,
        username: None,
    }
}

#[gpui::test]
fn starts_on_the_start_screen_with_recent_repositories_and_the_demo(cx: &mut TestAppContext) {
    let mut w = real(cx);
    assert!(w.has("start-screen"));
    assert!(w.has(&format!("repo-row-{SHOP}")));
    assert!(w.has("repo-row-demo"));
    let rows = shown_rows(start_rows(&w.st(), true, 0), "");
    assert_eq!(rows[0].path, SHOP);
    assert_eq!(
        rows[1].path,
        "Sample repository from the design (in memory)"
    );
    assert!(!w.has("start-no-recents"));
}

#[gpui::test]
fn open_folder_asks_for_a_folder_and_opens_it(cx: &mut TestAppContext) {
    let mut w = real(cx);
    w.click("start-card-open-folder");
    assert_eq!(w.bridge.as_ref().unwrap().lock().pick_folder_calls, 1);
    let s = w.st();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.name, "shop");
    assert_eq!(tab.kind, TabKind::Repo);
    assert!(!w.has("start-screen"));
}

#[gpui::test]
fn a_recent_repository_opens_in_place_of_the_start_tab(cx: &mut TestAppContext) {
    let mut w = real(cx);
    open_shop(&mut w);
    assert!(!w.has("start-screen"));
    let s = w.st();
    assert_eq!(s.tabs.len(), 1);
    assert_eq!(s.tabs[0].kind, TabKind::Repo);
    assert_eq!(s.repo.as_ref().map(|r| r.path.as_str()), Some(SHOP));
}

#[gpui::test]
fn the_commit_menu_offers_only_connected_actions(cx: &mut TestAppContext) {
    let mut w = real(cx);
    open_shop(&mut w);
    let id = w
        .st()
        .commits
        .iter()
        .find(|c| c.msg == "Add cart")
        .map(|c| c.id.clone())
        .unwrap();
    assert_eq!(id, oid(2));
    w.set(|s| {
        s.ctx = Some(ContextMenu {
            x: 300.0,
            y: 200.0,
            id: Some(id),
            lane: None,
        });
    });
    let labels: Vec<String> = context_entries(&w.st())
        .iter()
        .filter_map(|e| e.label().map(str::to_owned))
        .collect();
    assert!(labels.contains(&"Cherry-pick onto main".to_owned()));
    assert!(!labels.contains(&"Drop commit".to_owned()));
    assert!(w.has("menu-item-ctx-Cherry-pick onto main"));
    assert!(!w.has("menu-item-ctx-Drop commit"));
    w.click("menu-item-ctx-Checkout this commit");
    assert_eq!(
        w.bridge.as_ref().unwrap().ops(),
        [RepoOp::Checkout {
            target: oid(2),
            policy: None,
            detach: Some(true)
        }]
    );
}

#[gpui::test]
fn a_credential_prompt_asks_for_a_password_and_sends_the_answer(cx: &mut TestAppContext) {
    let mut w = real(cx);
    open_shop(&mut w);
    w.bridge.as_ref().unwrap().emit_credential(prompt(
        CredentialKind::Password,
        "Password for https://ana@git.example.com",
    ));
    w.settle();
    assert_eq!(w.st().modal, Some(Modal::Credential));
    assert!(w.has("dialog-credential"));
    assert!(dialog_title(&w.st()).unwrap().starts_with("Sign in"));
    let user = w.field("user");
    // The first field has focus (TS `autoFocus`).
    assert!(w.is_focused(&user));
    w.type_into(&user, "ana");
    let secret = w.field("secret");
    w.type_into(&secret, "tok");
    w.click("button-credential-submit");
    assert_eq!(
        answers(&w),
        [(
            "q1".to_owned(),
            CredentialAnswer::Credentials {
                username: Some("ana".to_owned()),
                password: Some("tok".to_owned()),
                remember: Some(Remember::Never),
            }
        )]
    );
    assert!(w.st().modal.is_none());
    assert!(!w.has("dialog-credential"));
}

#[gpui::test]
fn the_demo_is_still_one_click_away(cx: &mut TestAppContext) {
    let mut w = real(cx);
    w.click("repo-row-demo");
    let s = w.st();
    assert_eq!(s.tabs[s.active].id, "demo");
    assert_eq!(s.lanes[lane::CRLF].conflict.as_deref(), Some("main"));
    assert!(!w.has("start-screen"));
}

// ------------------------------------------------------------------ beyond the TS cases

#[gpui::test]
fn enter_submits_a_passphrase_remembered_for_the_session(cx: &mut TestAppContext) {
    let mut w = real(cx);
    open_shop(&mut w);
    w.bridge.as_ref().unwrap().emit_credential(prompt(
        CredentialKind::Passphrase,
        "Enter passphrase for key",
    ));
    w.settle();
    let secret = w.field("secret");
    assert!(
        w.modals()
            .read_with(w.window, |m, _| m.text_field("user").is_none())
    );
    assert!(w.is_focused(&secret));
    w.click("check-credential-remember");
    w.type_into(&secret, "hunter2");
    w.keys("enter");
    assert_eq!(
        answers(&w),
        [(
            "q1".to_owned(),
            CredentialAnswer::Credentials {
                username: None,
                password: Some("hunter2".to_owned()),
                remember: Some(Remember::Session),
            }
        )]
    );
}

#[gpui::test]
fn a_host_key_is_trusted_or_rejected_and_escape_declines(cx: &mut TestAppContext) {
    let mut w = real(cx);
    open_shop(&mut w);
    let bridge = w.bridge.clone().unwrap();
    bridge.emit_credential(prompt(CredentialKind::HostKey, "The authenticity of host…"));
    w.settle();
    assert_eq!(dialog_title(&w.st()).as_deref(), Some("Trust this host?"));
    assert!(!w.has("check-credential-remember"));
    w.click("button-credential-cancel");
    bridge.emit_credential(CredentialPrompt {
        request_id: "q2".to_owned(),
        ..prompt(CredentialKind::HostKey, "Again")
    });
    w.settle();
    w.click("button-credential-submit");
    bridge.emit_credential(CredentialPrompt {
        request_id: "q3".to_owned(),
        ..prompt(
            CredentialKind::Username,
            "Username for https://git.example.com",
        )
    });
    w.settle();
    w.keys("escape");
    assert_eq!(
        answers(&w),
        [
            ("q1".to_owned(), CredentialAnswer::HostKey { accept: false }),
            ("q2".to_owned(), CredentialAnswer::HostKey { accept: true }),
            ("q3".to_owned(), CredentialAnswer::Decline),
        ]
    );
    assert!(w.st().modal.is_none());
}

#[gpui::test]
fn an_empty_recent_list_says_so(cx: &mut TestAppContext) {
    let bridge = FakeBridge::new();
    bridge.lock().recent_list.clear();
    let mut w = open(cx, Some(bridge));
    assert!(w.has("start-no-recents"));
    assert!(w.has("repo-row-demo"));
}

#[gpui::test]
fn the_start_screen_shows_the_folder_being_opened(cx: &mut TestAppContext) {
    let mut w = real(cx);
    // What `open_repository` sets until the bridge answers.
    w.set(|s| s.opening = Some(SHOP.to_owned()));
    assert!(w.has("opening-screen"));
    assert!(w.has("opening-title"));
    assert!(!w.has("start-screen"));
    assert!(!w.has(&format!("repo-row-{SHOP}")));
    w.set(|s| s.opening = None);
    assert!(w.has("start-screen"));
    assert!(!w.has("opening-screen"));
}

// ------------------------------------------------------------------ folders without git (F-028)

const ART: &str = "/home/ana/art";

/// A window whose bridge says [`ART`] is a folder without git.
fn folder_bridge() -> std::sync::Arc<FakeBridge> {
    let bridge = FakeBridge::new();
    bridge.lock().open_result = Some(Err(gitaverse_ui_model::test_support::bridge_error(
        "NotARepository",
        "Not a git repository",
    )));
    bridge
}

#[gpui::test]
fn init_new_asks_for_a_folder_and_opens_the_init_dialog(cx: &mut TestAppContext) {
    let bridge = folder_bridge();
    bridge.lock().folder = Some(ART.to_owned());
    let mut w = open(cx, Some(bridge));
    w.click("start-card-init");
    assert_eq!(w.st().modal, Some(Modal::Init));
    assert!(w.has("dialog-init"));
    assert!(w.has(&format!("init-folder:{ART}")));
    assert_eq!(
        dialog_title(&w.st()).as_deref(),
        Some("Initialize git repository")
    );
    // The branch field has the focus and the default branch.
    let branch = w.field("init-branch");
    assert!(w.is_focused(&branch));
    assert_eq!(w.value(&branch), "main");
    // Escape cancels.
    w.press("escape");
    assert_eq!(w.st().modal, None);
}

#[gpui::test]
fn the_init_dialog_checks_the_branch_then_initialises_on_enter(cx: &mut TestAppContext) {
    let mut w = open(cx, Some(folder_bridge()));
    w.store.spawn(w.store.open_repository(ART));
    w.settle();
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
    w.store.init_active();
    w.settle();
    assert!(w.has("dialog-init"));
    // The template catalogue arrived: the pickers offer it.
    assert!(w.st().init.templates.is_some());
    w.click("select-init-gitignore");
    w.click("select-init-gitignore-Rust");
    assert_eq!(w.st().init.gitignore, ["Rust"]);
    w.click("check-init-readme");
    assert!(!w.st().init.readme);
    w.click("check-init-licence");
    assert!(w.st().init.licence);

    // A branch name git refuses: the error is shown under the field, nothing is sent.
    let branch = w.field("init-branch");
    w.type_into(&branch, "bad name");
    assert_eq!(w.st().init.branch, "bad name");
    w.press("enter");
    assert!(w.has("init-error-branch"));
    assert!(w.is_focused(&branch));
    assert_eq!(w.bridge.as_ref().unwrap().lock().init.inits.len(), 0);

    // Fixed, Enter initialises: the folder tab becomes the repository's tab.
    w.type_into(&branch, "trunk");
    assert!(!w.has("init-error-branch"));
    w.press("enter");
    let inits = w.bridge.as_ref().unwrap().lock().init.inits.clone();
    assert_eq!(inits.len(), 1);
    assert_eq!(inits[0].initial_branch.as_deref(), Some("trunk"));
    assert_eq!(inits[0].gitignore, ["Rust"]);
    assert!(!inits[0].readme);
    assert_eq!(inits[0].licence.as_deref(), Some("MIT"));
    assert_eq!(w.st().modal, None);
    let s = w.st();
    let tab = s.active_tab().unwrap();
    assert_eq!(tab.kind, TabKind::Repo);
    assert_eq!(tab.path.as_deref(), Some(ART));
}

#[gpui::test]
fn an_init_error_stays_in_the_dialog_and_the_buttons_wait_while_it_runs(cx: &mut TestAppContext) {
    let bridge = folder_bridge();
    bridge.lock().init.next_init = Some(Err(gitaverse_ui_model::InitError::general(
        "git was not found. Install git, then try again.",
    )));
    let mut w = open(cx, Some(bridge));
    w.store.spawn(w.store.open_repository(ART));
    w.settle();
    w.store.init_active();
    w.settle();
    w.click("button-init-submit");
    assert_eq!(w.st().modal, Some(Modal::Init));
    assert!(w.has("init-error-general"));
    assert_eq!(w.st().active_tab().unwrap().kind, TabKind::Folder);
    // While it runs, the status shows and Cancel does nothing.
    w.set(|s| s.init.running = true);
    assert!(w.has("init-running"));
    w.click("button-init-cancel");
    assert_eq!(w.st().modal, Some(Modal::Init));
    w.set(|s| s.init.running = false);
    w.click("button-init-cancel");
    assert_eq!(w.st().modal, None);
}
