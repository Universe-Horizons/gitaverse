use std::fmt::Write as _;

use super::*;

fn root(text: &str) -> Arc<Node> {
    yaml::parse(text).unwrap().remove(0)
}

#[test]
fn an_input_in_a_name_reads_as_per_its_path() {
    assert_eq!(
        readable_text("deploy-$[[ inputs.env ]]"),
        "deploy-per inputs.env"
    );
    assert_eq!(
        readable_text("test $[[ inputs.suite | expand_vars ]] now"),
        "test per inputs.suite now"
    );
    assert_eq!(readable_text("$[[ 'x' ]]"), "per expression");
    assert_eq!(readable_text("build"), "build");
    assert_eq!(readable_text("odd $[[ inputs.x"), "odd $[[ inputs.x");
}

#[test]
fn extends_applies_templates_last_name_first_and_merges_mappings() {
    let r = root(
        ".a:\n  stage: build\n  variables:\n    A: x\n    B: x\n  script: [a]\n.b:\n  stage: test\n  variables:\n    B: y\n  extends: .c\n.c:\n  when: manual\n  extends: .b\njob:\n  extends: [.a, .b]\n  variables:\n    C: z\n",
    );
    let job = resolved(
        &r,
        r.get("job").unwrap(),
        0,
        &mut vec!["job".to_owned()],
        &mut Work::new(),
    );
    assert_eq!(
        job.get_str("stage"),
        Some("test"),
        "the last name listed wins"
    );
    let vars: Vec<&str> = job
        .get("variables")
        .unwrap()
        .entries()
        .iter()
        .filter_map(Entry::key_str)
        .collect();
    assert_eq!(vars, ["C", "B", "A"]);
    assert_eq!(
        job.get("variables").unwrap().get_str("B"),
        Some("y"),
        "a later template's key wins over an earlier one's"
    );
    assert_eq!(
        job.get_str("when"),
        Some("manual"),
        "a template's extends is followed"
    );
    assert_eq!(
        job.get("script").unwrap().items().len(),
        1,
        "a list is replaced, not merged"
    );
}

#[test]
fn a_reference_stands_for_the_key_it_names_one_hop_deep() {
    let r = root(
        ".setup:\n  script:\n    - npm ci\n    - !reference [.deeper, script]\n.deeper:\n  script: [cargo build]\njob:\n  script:\n    - !reference [.setup, script]\n    - npm test\n    - !reference [.missing, script]\n",
    );
    let script = r.get("job").unwrap().get("script").unwrap();
    let texts: Vec<String> = commands(&r, script, &mut Work::new())
        .iter()
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect();
    assert_eq!(texts, ["npm ci", "npm test"]);
    let whole = root(".t:\n  script: [make]\njob:\n  script: !reference [.t, script]\n");
    let script = whole.get("job").unwrap().get("script").unwrap();
    assert_eq!(commands(&whole, script, &mut Work::new()).len(), 1);
}

#[test]
fn conditions_name_what_starts_the_pipeline() {
    let kinds = |c: &str| -> Vec<(TriggerKind, Option<String>)> { condition_triggers(c) };
    assert_eq!(
        kinds("$CI_PIPELINE_SOURCE == \"merge_request_event\""),
        [(TriggerKind::PullRequest, None)]
    );
    assert_eq!(
        kinds("$CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH"),
        [(TriggerKind::Push, Some("default branch".to_owned()))]
    );
    assert_eq!(
        kinds("$CI_COMMIT_REF_NAME == 'main' && $CI_PIPELINE_SOURCE == 'push'"),
        [
            (TriggerKind::Push, None),
            (TriggerKind::Push, Some("main".to_owned()))
        ]
    );
    assert_eq!(kinds("$CI_COMMIT_TAG"), [(TriggerKind::Tag, None)]);
    assert_eq!(kinds("$CI_COMMIT_TAG == null"), []);
    assert_eq!(
        kinds("$CI_PIPELINE_SOURCE == \"parent_pipeline\""),
        [(TriggerKind::WorkflowCall, None)]
    );
    assert_eq!(kinds("$DEPLOY == \"yes\""), []);
}

#[test]
fn stages_keep_pre_first_and_post_last() {
    assert_eq!(
        stages(&root("stages: [deploy, .post, build]\n")),
        [".pre", "deploy", "build", ".post"]
    );
    assert_eq!(stages(&root("a: 1\n")), DEFAULT_STAGES);
}

/// The facts of one `.gitlab-ci.yml` holding `text`.
fn pipeline_facts(text: String) -> Facts {
    let file = gitaverse_arch_model::SourceFile {
        path: Arc::from(".gitlab-ci.yml"),
        role: gitaverse_arch_model::FileRole::Pipeline,
        text: Arc::from(text),
    };
    crate::detect(&[], &[file])
}

fn coverage_notes(facts: &Facts) -> Vec<String> {
    facts
        .notes
        .iter()
        .filter(|n| n.kind == NoteKind::Coverage)
        .map(|n| n.text.to_string())
        .collect()
}

#[test]
fn templates_that_each_extend_many_templates_stop_at_the_work_limit_with_a_note() {
    // Eleven levels of four templates, each extending the four of the next level: following
    // them all is 4^10 applications, so the limit must cut it (before the limit this took
    // minutes for five templates a level).
    let mut text = String::from("job:\n  extends: [.t0a, .t0b, .t0c, .t0d]\n  script: [make]\n");
    for level in 0..11 {
        for c in ['a', 'b', 'c', 'd'] {
            let n = level + 1;
            let _ = writeln!(
                text,
                ".t{level}{c}:\n  extends: [.t{n}a, .t{n}b, .t{n}c, .t{n}d]\n  variables: {{V{level}{c}: x}}"
            );
        }
    }
    let facts = pipeline_facts(text);
    assert_eq!(facts.pipelines.len(), 1);
    let notes = coverage_notes(&facts);
    assert!(
        notes.iter().any(|n| n.contains("were applied in part")),
        "{notes:?}"
    );
}

#[test]
fn mappings_shared_through_aliases_stop_at_the_work_limit_with_a_note() {
    // Each level is three aliases of the one before: 3^14 entries to merge.
    let mut text = String::from("x0: &a0 {k: v}\n");
    for i in 1..15 {
        let p = i - 1;
        let _ = writeln!(text, "x{i}: &a{i} {{k1: *a{p}, k2: *a{p}, k3: *a{p}}}");
    }
    text.push_str(".t:\n  <<: *a14\n  script: [make]\njob:\n  extends: .t\n  <<: *a14\n");
    let facts = pipeline_facts(text);
    let notes = coverage_notes(&facts);
    assert!(
        notes.iter().any(|n| n.contains("were applied in part")),
        "{notes:?}"
    );
}

#[test]
fn the_order_of_two_large_stages_stops_at_the_needs_limit_with_a_note() {
    let mut text = String::from("stages: [a, b]\n");
    for i in 0..250 {
        let _ = writeln!(text, "a{i}: {{stage: a, script: [make]}}");
    }
    for i in 0..250 {
        let _ = writeln!(text, "b{i}: {{stage: b, script: [make]}}");
    }
    let facts = pipeline_facts(text);
    let needs: usize = facts.pipelines[0].jobs.iter().map(|j| j.needs.len()).sum();
    assert!(needs <= MAX_STAGE_NEEDS, "{needs} needs");
    assert!(needs > 0, "the jobs within the limit keep their order");
    let notes = coverage_notes(&facts);
    assert!(notes.iter().any(|n| n.contains("is drawn as")), "{notes:?}");
}
