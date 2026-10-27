//! Port of `src/schemas.prop.test.ts`: property tests of the wire schemas and DTO helpers.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "test code")]

use gitaverse_api::{Issues, Payload, Validate, decode_params};
use gitaverse_api_rewrite::{
    ConflictsMarkResolvedParams, MergeRunParams, PlanCommitDto, PlanEntryDto, dto, has_control,
};
use gitaverse_application::{FromTodoOptions, PlanEntry, RebasePlan};
use proptest::prelude::*;
use serde_json::json;

const REPO_ID: &str = "r-1";

fn merge_ok(source: &str) -> bool {
    decode_params::<MergeRunParams>(Payload::Json(
        json!({ "repoId": REPO_ID, "source": source }),
    ))
    .is_ok()
}

fn bad_char() -> impl Strategy<Value = char> {
    prop::sample::select(vec!['\0', '\n', '\r', '\t', '\x01', '\x1f', '\x7f'])
}

fn text(max: usize) -> impl Strategy<Value = String> {
    prop::collection::vec(any::<char>(), 0..=max).prop_map(|cs| cs.into_iter().collect())
}

fn entry_valid(e: &PlanEntryDto) -> bool {
    let back: Result<PlanEntryDto, _> = serde_json::from_value(serde_json::to_value(e).unwrap());
    let Ok(back) = back else {
        return false;
    };
    let mut issues = Issues::new();
    back.validate(&mut issues);
    issues.is_empty()
}

fn entry() -> impl Strategy<Value = PlanEntryDto> {
    let hex = "[0-9a-f]{40}";
    let subject = text(40).prop_filter("no control characters", |s| !has_control(s));
    let action = prop::sample::select(vec!["pick", "reword", "edit", "squash", "fixup", "drop"]);
    prop_oneof![
        (action, hex, prop::option::of(subject)).prop_map(|(action, oid, subject)| {
            let c = PlanCommitDto {
                subject,
                ..PlanCommitDto::new(oid)
            };
            match action {
                "pick" => PlanEntryDto::Pick(c),
                "reword" => PlanEntryDto::Reword(c),
                "edit" => PlanEntryDto::Edit(c),
                "squash" => PlanEntryDto::Squash(c),
                "fixup" => PlanEntryDto::Fixup(c),
                _ => PlanEntryDto::Drop(c),
            }
        }),
        "[a-z][a-z0-9 -]{0,30}".prop_map(|command| PlanEntryDto::Exec { command }),
        Just(PlanEntryDto::Break {}),
    ]
}

fn plan_of(entries: &[PlanEntryDto]) -> RebasePlan {
    let entries: Vec<PlanEntry> = entries.iter().map(dto::to_plan_entry).collect();
    RebasePlan::of(&entries, None)
}

proptest! {
    #[test]
    fn revision_schemas_accept_every_control_free_revision_that_does_not_start_with_a_dash(
        source in prop::collection::vec(any::<char>(), 1..=200)
            .prop_map(|cs| cs.into_iter().collect::<String>())
            .prop_filter("a valid revision", |s| !has_control(s) && !s.starts_with('-'))
    ) {
        prop_assert!(merge_ok(&source));
    }

    #[test]
    fn revision_schemas_refuse_every_revision_with_a_leading_dash_or_a_control_character(
        a in text(40),
        bad in bad_char(),
        b in text(40),
        leading in any::<bool>(),
    ) {
        let source = if leading { format!("-{a}{b}") } else { format!("{a}{bad}{b}") };
        prop_assert!(!merge_ok(&source));
    }

    #[test]
    fn revision_schemas_refuse_a_control_character_in_any_path_of_a_path_list(
        xs in prop::collection::vec(
            prop::collection::vec(any::<char>(), 1..=20)
                .prop_map(|cs| cs.into_iter().collect::<String>())
                .prop_filter("no control characters", |s| !has_control(s)),
            0..=5,
        ),
        bad in bad_char(),
    ) {
        let mut paths = xs;
        paths.push(format!("p{bad}q"));
        let ok = decode_params::<ConflictsMarkResolvedParams>(Payload::Json(
            json!({ "repoId": REPO_ID, "paths": paths }),
        ))
        .is_ok();
        prop_assert!(!ok);
    }

    #[test]
    fn plan_entries_survive_the_schema_the_plan_and_the_dto_unchanged(
        raw in prop::collection::vec(entry(), 1..=12)
    ) {
        for e in &raw {
            prop_assert!(entry_valid(e));
        }
        let plan = plan_of(&raw);
        let wire: Vec<PlanEntryDto> = plan.entries().iter().map(dto::plan_entry).collect();
        for e in &wire {
            prop_assert!(entry_valid(e));
        }
        let again = plan_of(&wire);
        prop_assert_eq!(again.entries(), plan.entries());
    }

    #[test]
    fn plan_entries_the_todo_of_a_dto_plan_parses_back_to_the_same_entries(
        raw in prop::collection::vec(entry(), 1..=12)
    ) {
        let plan = plan_of(&raw);
        let wire = dto::plan(&plan);
        let back = RebasePlan::from_todo(&wire.todo, &FromTodoOptions::default());
        prop_assert!(back.is_ok());
        let back = back.unwrap();
        prop_assert_eq!(back.entries(), plan.entries());
    }
}
