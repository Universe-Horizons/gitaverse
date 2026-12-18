//! The pinned baseline of the Export dialog: its label, what each Since pins, and the dialog's
//! choice when it opens.

use std::sync::Arc;

use super::*;
use crate::architecture::{ArchBaselines, ArchCommit, ArchTag, ExportPrefs};
use crate::demo::utc_millis;

/// A whole SHA-1 commit id starting with `a1b2c3d`.
const OID: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
/// 9 Nov 2026, 15:30 UTC.
const NINE_NOV: i64 = utc_millis(2026, 11, 9, 15, 30);

fn commit(oid: &str, time_ms: i64) -> ArchCommit {
    ArchCommit {
        oid: oid.to_owned(),
        time_ms,
        summary: "a commit".to_owned(),
    }
}

fn tags(names: &[&str]) -> ArchBaselines {
    ArchBaselines {
        tags: names
            .iter()
            .map(|n| ArchTag {
                name: (*n).to_owned(),
                commit: commit(OID, NINE_NOV),
            })
            .collect(),
        ..ArchBaselines::default()
    }
}

fn repo(since: Since, baseline: BaselineState) -> ArchView {
    ArchView {
        repository: true,
        since,
        baseline,
        baseline_model: Some(Arc::new(ArchModel::default())),
        ..ArchView::default()
    }
}

fn ready(oid: Option<&str>, time_ms: Option<i64>) -> BaselineState {
    BaselineState::Ready {
        label: "30 days ago".to_owned(),
        oid: oid.map(str::to_owned),
        time_ms,
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "compared with the choice's optional pins"
)]
fn pinned(rev: &str, label: &str) -> Option<PinnedBaseline> {
    Some(PinnedBaseline {
        rev: rev.to_owned(),
        label: label.to_owned(),
    })
}

#[test]
fn a_whole_commit_id_reads_its_seven_characters_and_its_date_in_utc() {
    assert_eq!(pin_label(OID, Some(NINE_NOV)), "a1b2c3d, 9 Nov 2026");
    assert_eq!(pin_label(OID, None), "a1b2c3d");
    let sha256 = "a1b2c3d".repeat(10).chars().take(64).collect::<String>();
    assert!(is_commit_id(&sha256));
    assert_eq!(pin_label(&sha256, Some(NINE_NOV)), "a1b2c3d, 9 Nov 2026");
    assert_eq!(pin_label(&sha256, None), "a1b2c3d");
    let upper = OID.to_uppercase();
    assert_eq!(pin_label(&upper, Some(NINE_NOV)), "A1B2C3D, 9 Nov 2026");
}

#[test]
fn a_tag_a_short_id_and_anything_typed_are_their_own_label() {
    for rev in [
        "v1.4.0",
        "a1b2c3d",
        "a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
        "a1b2c3d4e5f60718293a4b5c6d7e8f90123456789",
        "g1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
        "HEAD~3",
        "main",
    ] {
        assert!(!is_commit_id(rev), "{rev}");
        assert_eq!(pin_label(rev, Some(NINE_NOV)), rev);
        assert_eq!(pin_label(rev, None), rev);
    }
}

#[test]
fn the_date_is_the_one_of_utc_around_midnight() {
    let midnight = utc_millis(2026, 11, 10, 0, 0);
    assert_eq!(
        pin_label(OID, Some(midnight - 1_000)),
        "a1b2c3d, 9 Nov 2026"
    );
    assert_eq!(
        pin_label(OID, Some(midnight + 1_000)),
        "a1b2c3d, 10 Nov 2026"
    );
    let new_year = utc_millis(2027, 1, 1, 0, 0);
    assert_eq!(
        pin_label(OID, Some(new_year - 1_000)),
        "a1b2c3d, 31 Dec 2026"
    );
    assert_eq!(pin_label(OID, Some(new_year)), "a1b2c3d, 1 Jan 2027");
}

#[test]
fn a_tag_or_a_typed_revision_is_pinned_as_it_is() {
    let v = repo(Since::Tag("v1.4.0".to_owned()), BaselineState::Loading);
    assert_eq!(pinned_baseline(&v), pinned("v1.4.0", "v1.4.0"));
    let v = repo(Since::Rev(" main~2 ".to_owned()), BaselineState::Loading);
    assert_eq!(pinned_baseline(&v), pinned("main~2", "main~2"));
    let v = repo(Since::Rev("  ".to_owned()), BaselineState::Loading);
    assert_eq!(pinned_baseline(&v), None);
    // A whole commit id typed reads as a pinned commit does, with its date once it is read.
    let v = repo(Since::Rev(OID.to_owned()), BaselineState::Loading);
    assert_eq!(pinned_baseline(&v), pinned(OID, "a1b2c3d"));
    let v = repo(Since::Rev(OID.to_owned()), ready(Some(OID), Some(NINE_NOV)));
    assert_eq!(pinned_baseline(&v), pinned(OID, "a1b2c3d, 9 Nov 2026"));
}

#[test]
fn a_relative_choice_pins_the_commit_it_resolves_to_once_it_is_ready() {
    for since in [Since::LastCommit, Since::CommitsAgo(10), Since::DaysAgo(30)] {
        let v = repo(since.clone(), ready(Some(OID), Some(NINE_NOV)));
        assert_eq!(
            pinned_baseline(&v),
            pinned(OID, "a1b2c3d, 9 Nov 2026"),
            "{since:?}"
        );
        for not_yet in [
            BaselineState::Loading,
            BaselineState::None,
            BaselineState::Unavailable("gone".to_owned()),
            ready(None, None),
        ] {
            let v = repo(since.clone(), not_yet);
            assert_eq!(pinned_baseline(&v), None, "{since:?}");
        }
    }
}

#[test]
fn the_saved_model_and_nothing_pin_the_newest_tag_when_there_is_one() {
    for since in [Since::Saved, Since::Nothing, Since::Auto] {
        let mut v = repo(since.clone(), ready(None, None));
        assert_eq!(pinned_baseline(&v), None, "{since:?}");
        v.baselines = Some(Arc::new(tags(&["v2.0.0", "v1.0.0"])));
        assert_eq!(pinned_baseline(&v), pinned("v2.0.0", "v2.0.0"), "{since:?}");
    }
}

#[test]
fn a_folder_without_git_pins_nothing_and_the_check_box_says_why() {
    let mut v = repo(Since::Tag("v1".to_owned()), BaselineState::Loading);
    v.repository = false;
    assert_eq!(pinned_baseline(&v), None);
    let c = export_changes_choice(&v);
    assert_eq!(
        c,
        ExportChangesChoice {
            pinned: None,
            on: false,
            view_choice: None,
            disabled: Some(EXPORT_CHANGES_DISABLED.to_owned()),
        }
    );
    assert_eq!(export_changes_text(&c), "What changed");
    assert_eq!(
        EXPORT_CHANGES_DISABLED,
        "Choose a commit or a tag in Since to export what changed."
    );
}

#[test]
fn the_dialog_opens_on_the_remembered_pin_and_offers_the_views_when_it_differs() {
    // Nothing remembered: the view's pin, off.
    let v = repo(Since::DaysAgo(30), ready(Some(OID), Some(NINE_NOV)));
    let c = export_changes_choice(&v);
    assert_eq!(c.pinned, pinned(OID, "a1b2c3d, 9 Nov 2026"));
    assert!(!c.on);
    assert_eq!(c.view_choice, None);
    assert_eq!(c.disabled, None);
    assert_eq!(
        export_changes_text(&c),
        "What changed since a1b2c3d, 9 Nov 2026"
    );
    // Remembered and the view's baseline: on, with the date.
    let mut v = v;
    v.export_prefs = ExportPrefs {
        changes_since: Some(Arc::from(OID)),
        ..ExportPrefs::default()
    };
    let c = export_changes_choice(&v);
    assert_eq!(c.pinned, pinned(OID, "a1b2c3d, 9 Nov 2026"));
    assert!(c.on);
    assert_eq!(c.view_choice, None);
    // Remembered, the view moved on to a tag: the seven characters until the base is read, and
    // the link to the view's tag.
    v.since = Since::Tag("v2".to_owned());
    v.baseline = ready(Some("b".repeat(40).as_str()), Some(NINE_NOV));
    let c = export_changes_choice(&v);
    assert_eq!(c.pinned, pinned(OID, "a1b2c3d"));
    assert!(c.on);
    assert_eq!(c.view_choice, pinned("v2", "v2"));
    assert_eq!(
        export_view_choice_text(c.view_choice.as_ref().unwrap()),
        "Use the view's: v2"
    );
    // Remembered, nothing to offer: on, and no link.
    v.since = Since::Nothing;
    v.baseline = BaselineState::None;
    let c = export_changes_choice(&v);
    assert_eq!(
        (c.pinned, c.on, c.view_choice, c.disabled),
        (pinned(OID, "a1b2c3d"), true, None, None)
    );
    // Nothing remembered and nothing to pin: disabled.
    v.export_prefs = ExportPrefs::default();
    let c = export_changes_choice(&v);
    assert_eq!(c.pinned, None);
    assert_eq!(c.disabled.as_deref(), Some(EXPORT_CHANGES_DISABLED));
}

#[test]
fn the_views_base_is_its_baseline_when_that_is_the_pin() {
    let v = repo(Since::DaysAgo(30), ready(Some(OID), Some(NINE_NOV)));
    let (model, time) = view_base(&v, OID).unwrap();
    assert!(Arc::ptr_eq(&model, v.baseline_model.as_ref().unwrap()));
    assert_eq!(time, Some(NINE_NOV));
    assert!(view_base(&v, "v1").is_none());
    let v = repo(
        Since::Tag("v1".to_owned()),
        ready(Some(OID), Some(NINE_NOV)),
    );
    assert!(view_base(&v, "v1").is_some());
    assert!(view_base(&v, OID).is_some(), "the tag's commit");
    let v = repo(Since::Tag("v1".to_owned()), BaselineState::Loading);
    assert!(view_base(&v, "v1").is_none(), "not read yet");
    let v = repo(Since::Saved, ready(None, None));
    assert!(view_base(&v, "v1").is_none(), "the saved model is no pin");
}
