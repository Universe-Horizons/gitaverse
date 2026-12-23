use super::*;
use crate::plan::tests::measure;

fn own(text: &str) -> Name {
    Name::new(
        NameKind::Own {
            lane: 3,
            head: false,
        },
        text,
        format!("{text}\n2 ahead"),
    )
}

fn conflict() -> Name {
    Name::new(NameKind::Conflict { lane: 3 }, "1 conflict", "Conflicts")
}

fn state() -> Name {
    Name::new(NameKind::State, "↑2", "↑2")
}

fn tag(text: &str) -> Name {
    Name::new(NameKind::Tag, text, format!("Tag {text}"))
}

fn origin() -> Name {
    Name::new(NameKind::Remote, "origin", "origin is here")
}

/// What is drawn: the folder and the name of each, `~` after one that is cut.
fn drawn(names: &Names) -> Vec<String> {
    names
        .shown
        .iter()
        .map(|n| {
            let cut = if n.cut { "~" } else { "" };
            format!("{}{}{cut}", n.folder_text, n.name.parts().1)
        })
        .collect()
}

#[test]
fn with_enough_room_every_name_is_whole() {
    let names = fit(
        vec![own("feature/seed-search"), state(), tag("v2"), origin()],
        600.0,
        &measure,
    );
    assert_eq!(drawn(&names), ["feature/seed-search", "↑2", "v2", "origin"]);
    assert_eq!(names.more, None);
    assert!(names.have_leader());
    assert_eq!(fit(Vec::new(), 600.0, &measure), Names::default());
}

/// The mark of a branch that another worktree has keeps its room when the name is cut, and the
/// words are there when the pill is not.
#[test]
fn the_mark_of_another_worktree_stays_and_is_said_in_words() {
    let worktree = Worktree {
        path: "/code/garden-seeds".to_owned(),
        branch: Some("feature/seed-search".to_owned()),
        ..Worktree::default()
    };
    let plain = || own("feature/seed-search");
    let marked = || plain().used_in(&worktree);
    let pill = marked();
    assert_eq!(
        (pill.title.as_str(), pill.label.as_str()),
        (
            "feature/seed-search\n2 ahead\nChecked out in garden-seeds",
            "feature/seed-search\n2 ahead, checked out in garden-seeds"
        )
    );
    let mark = size(pm::ICON) + gap();
    let whole = |name| fit(vec![name], 600.0, &measure);
    assert_eq!(whole(marked()).width, whole(plain()).width + mark);
    let narrow = |name| fit(vec![name], 100.0, &measure);
    assert_eq!(narrow(marked()).width, 100.0);
    assert_eq!(
        narrow(marked()).shown[0].text,
        narrow(plain()).shown[0].text - mark
    );
    let hidden = Name::new(NameKind::Branch { shared: None }, "docs", "docs");
    let names = fit(vec![plain(), hidden.used_in(&worktree)], 150.0, &measure);
    assert_eq!(
        names.more.unwrap().title,
        "docs, checked out in garden-seeds"
    );
}

/// The order things go in as the room gets smaller: the folder, the least important names, how
/// the branch stands, and only then all but the start of the name.
#[test]
fn a_smaller_room_cuts_names_first_and_then_hides_the_least_important() {
    let all = || vec![own("feature/seed-search"), state(), tag("v2"), origin()];
    let mut seen: Vec<(Vec<String>, Option<String>)> = Vec::new();
    for max in (40..=320).rev().map(f64::from) {
        let names = fit(all(), max, &measure);
        let now = (drawn(&names), names.more.map(|m| m.text));
        if seen.last() != Some(&now) {
            seen.push(now);
        }
        assert!(
            names.shown[0].name.kind == own("x").kind,
            "the branch stays"
        );
        if max >= 60.0 {
            assert!(names.width <= max, "{} in {max}", names.width);
        }
    }
    let seen: Vec<(Vec<&str>, Option<&str>)> = seen
        .iter()
        .map(|(names, more)| (names.iter().map(String::as_str).collect(), more.as_deref()))
        .collect();
    assert_eq!(
        seen,
        [
            (vec!["feature/seed-search", "↑2", "v2", "origin"], None),
            (vec!["…/seed-search~", "↑2", "v2", "origin"], None),
            (vec!["seed-search~", "↑2", "v2", "origin"], None),
            (vec!["…/seed-search~", "↑2", "v2"], Some("+1")),
            (vec!["seed-search~", "↑2", "v2"], Some("+1")),
            (vec!["…/seed-search~", "↑2"], Some("+2")),
            (vec!["seed-search~", "↑2"], Some("+2")),
            (vec!["seed-search~"], Some("+2")),
            // The room of the "+2" goes to the name.
            (vec!["…/seed-search~"], None),
            (vec!["seed-search~"], None),
        ]
    );
}

#[test]
fn what_is_hidden_is_listed_in_a_tooltip() {
    let names = fit(
        vec![own("feature/seed-search"), tag("v2.4.0-rc.1"), origin()],
        150.0,
        &measure,
    );
    let more = names.more.unwrap();
    assert_eq!(
        (more.text.as_str(), more.title.as_str()),
        ("+2", "Tag v2.4.0-rc.1\norigin is here")
    );
    // Without room for the "+2" the name that is left has the list.
    let names = fit(vec![own("feature/seed-search"), origin()], 90.0, &measure);
    assert_eq!(names.more, None);
    assert_eq!(
        names.shown[0].name.title,
        "feature/seed-search\n2 ahead\norigin is here"
    );
}

/// How a branch stands is in its own tooltip: it is no name that "+1" would count.
#[test]
fn a_state_without_room_is_not_counted() {
    let names = fit(vec![own("feature/seed-search"), state()], 110.0, &measure);
    assert_eq!(drawn(&names), ["seed-search"].map(|n| format!("{n}~")));
    assert_eq!(names.more, None);
}

/// A conflict must not disappear behind a "+1": its icon alone stays.
#[test]
fn a_conflict_keeps_its_icon() {
    let names = fit(
        vec![own("fix/frost-alerts"), conflict(), state(), origin()],
        180.0,
        &measure,
    );
    let icon = &names.shown[1];
    assert_eq!(icon.name.kind, NameKind::Conflict { lane: 3 });
    assert_eq!(icon.text, 0.0);
    assert!(names.width <= 180.0);
}

#[test]
fn a_chip_of_merged_work_alone_has_no_leader() {
    let chip = Name::new(NameKind::Fold, "3 commits", "Show");
    assert!(!fit(vec![chip.clone()], 300.0, &measure).have_leader());
    assert!(fit(vec![tag("v1"), chip], 300.0, &measure).have_leader());
}
