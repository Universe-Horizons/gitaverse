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
    let job = resolved(&r, r.get("job").unwrap(), 0, &mut vec!["job".to_owned()]);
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
    let texts: Vec<String> = commands(&r, script)
        .iter()
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect();
    assert_eq!(texts, ["npm ci", "npm test"]);
    let whole = root(".t:\n  script: [make]\njob:\n  script: !reference [.t, script]\n");
    let script = whole.get("job").unwrap().get("script").unwrap();
    assert_eq!(commands(&whole, script).len(), 1);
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
