//! Which dialog shows, its title (the accessible name), and the dialogs' data (TS
//! `Modals.tsx`).

use gitaverse_ui_model::demo::{lane, short_sha};
use gitaverse_ui_model::{
    Callback, Confirm, CredentialKind, CredentialPrompt, Modal, RebaseAction, ResetMode,
    initial_state,
};
use gitaverse_ui_theme::Theme;

use super::*;

fn confirm(title: &str) -> Confirm {
    Confirm {
        title: title.to_owned(),
        body: String::new(),
        label: "OK".to_owned(),
        danger: false,
        run: Callback::new(|| {}),
    }
}

#[test]
fn the_confirmation_comes_first() {
    let mut s = initial_state(false);
    assert_eq!(Dialog::of(&s), None);
    assert_eq!(dialog_title(&s), None);
    s.modal = Some(Modal::Keys);
    assert_eq!(Dialog::of(&s), Some(Dialog::Modal(Modal::Keys)));
    s.confirm = Some(confirm("Discard changes to lanes.ts?"));
    assert_eq!(Dialog::of(&s), Some(Dialog::Confirm));
    assert_eq!(
        dialog_title(&s).as_deref(),
        Some("Discard changes to lanes.ts?")
    );
    assert_eq!(Dialog::Confirm.name(), "confirm");
}

#[test]
fn every_dialog_is_named_by_its_title() {
    let mut s = initial_state(false);
    let title = |s: &AppState, m: Modal| {
        let mut s = s.clone();
        s.modal = Some(m);
        dialog_title(&s).unwrap_or_default()
    };
    s.ir_lane = lane::MINIMAP;
    s.ir_onto = lane::DEVELOP;
    assert_eq!(
        title(&s, Modal::InteractiveRebase),
        "Interactive rebase feature/graph-minimap onto develop"
    );
    assert_eq!(
        title(&s, Modal::ForcePush),
        "Force push develop with lease?"
    );
    assert_eq!(
        title(&s, Modal::PushUpstream),
        "Push to a new remote branch"
    );
    assert_eq!(title(&s, Modal::Reset), "Reset develop to");
    s.co_target = Some(lane::MAIN);
    assert_eq!(title(&s, Modal::Checkout), "Checkout main");
    let id = s.commits[0].id.clone();
    s.branch_at = Some(id.clone());
    assert_eq!(
        title(&s, Modal::Branch),
        format!("Create branch at {}", short_sha(&id))
    );
    assert_eq!(title(&s, Modal::Keys), "Keyboard shortcuts");
    assert_eq!(title(&s, Modal::Clone), "Clone a repository");
    assert_eq!(title(&s, Modal::PullRequest), "Create pull request");

    // The credential dialog shows only with a prompt.
    assert_eq!(title(&s, Modal::Credential), "");
    s.credential = Some(CredentialPrompt {
        request_id: "q1".to_owned(),
        kind: CredentialKind::Password,
        prompt: "Password".to_owned(),
        host: None,
        username: None,
    });
    assert_eq!(title(&s, Modal::Credential), "Sign in");
    if let Some(p) = &mut s.credential {
        p.host = Some("git.example.com".to_owned());
    }
    assert_eq!(title(&s, Modal::Credential), "Sign in to git.example.com");
    if let Some(p) = &mut s.credential {
        p.kind = CredentialKind::HostKey;
    }
    assert_eq!(title(&s, Modal::Credential), "Trust this host?");
}

#[test]
fn dialog_names_are_stable() {
    let names: Vec<&str> = [
        Modal::InteractiveRebase,
        Modal::ForcePush,
        Modal::PushUpstream,
        Modal::Reset,
        Modal::Checkout,
        Modal::Branch,
        Modal::Keys,
        Modal::Clone,
        Modal::PullRequest,
        Modal::Credential,
    ]
    .into_iter()
    .map(|m| Dialog::Modal(m).name())
    .collect();
    assert_eq!(
        names,
        [
            "ir",
            "force",
            "push-upstream",
            "reset",
            "checkout",
            "branch",
            "keys",
            "clone",
            "pr",
            "credential"
        ]
    );
}

#[test]
fn reset_modes_explain_what_is_lost() {
    let modes = reset_modes(2, 3);
    assert_eq!(modes[0].0, ResetMode::Soft);
    assert_eq!(modes[1].1, "Mixed");
    assert_eq!(
        modes[2].2,
        "Moves the branch and discards 5 sets of changes (3 commits, 2 working files)."
    );
}

#[test]
fn the_shortcut_sheet_lists_every_group() {
    let titles: Vec<&str> = KEY_GROUPS.iter().map(|g| g.0).collect();
    assert_eq!(
        titles,
        [
            "Navigate",
            "Stage & commit",
            "Branches",
            "Interactive rebase",
            "Layout",
            "Imagination"
        ]
    );
    assert_eq!(KEY_GROUPS.iter().map(|g| g.1.len()).sum::<usize>(), 34);
    assert_eq!(KEY_GROUPS[4].1[2], ("Ctrl /", "This sheet"));
    // Rust addition: Imagination's canvas keys, from the view model's map.
    assert_eq!(KEY_GROUPS[5].1[0], ("Ctrl Shift D", "Open Imagination"));
}

#[test]
fn rebase_actions_are_coloured() {
    let t = Theme::DARK;
    assert_eq!(action_color(RebaseAction::Pick, &t), t.text);
    assert_eq!(action_color(RebaseAction::Reword, &t), t.accent);
    assert_eq!(action_color(RebaseAction::Squash, &t), t.warn);
    assert_eq!(action_color(RebaseAction::Fixup, &t), t.warn);
    assert_eq!(action_color(RebaseAction::Drop, &t), t.del);
    assert_eq!(
        action_color(RebaseAction::Edit, &t),
        gitaverse_ui_theme::palette::LANE_COLORS[0]
    );
}
