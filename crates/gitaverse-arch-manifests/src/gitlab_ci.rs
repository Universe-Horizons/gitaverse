//! The GitLab CI detector: the pipeline of `.gitlab-ci.yml` at the repository's root, its
//! triggers, and its jobs with their order, environments and recognised commands.
//!
//! A job is read after its templates are applied (`extends`, followed to ten levels; a cycle ends
//! the walk), and a `!reference [<job>, <key>]` stands for that key of that job, one hop deep.
//! Hidden jobs (keys that start with a dot) are templates that never run: never a job. `include`
//! is not followed: one note says how many entries it has.

use std::sync::{Arc, LazyLock};

use gitaverse_arch_model::{
    Confidence, Facts, JobFact, Note, NoteKind, PipelineFact, PipelineSystem, StepFact, Trigger,
    TriggerKind,
};
use regex::Regex;

use crate::common::{Input, evidence, readable, unreadable};
use crate::files::FileKind;
use crate::github_actions::run_kind;
use crate::yaml::{self, Entry, Node, Value};

/// The detector's name.
pub(crate) const NAME: &str = "gitlab-ci";

/// Top-level keys that are not jobs.
const KEYWORDS: [&str; 11] = [
    "default",
    "include",
    "stages",
    "variables",
    "workflow",
    "spec",
    "image",
    "services",
    "cache",
    "before_script",
    "after_script",
];

/// GitLab's stages when `stages` is missing.
const DEFAULT_STAGES: [&str; 5] = [".pre", "build", "test", "deploy", ".post"];

/// The stage of a job without `stage`.
const DEFAULT_STAGE: &str = "test";

/// How deep `extends` is followed.
const MAX_EXTENDS: usize = 10;

/// The most work spent applying templates in one pipeline: each template applied and each entry
/// merged counts one. Templates that extend many templates each, or mappings shared through
/// aliases, would otherwise make the work grow exponentially with the file.
const MAX_TEMPLATE_WORK: u32 = 1_000_000;

/// The most `needs` one pipeline gets from the order of its stages (a job without `needs` waits
/// for every job of the nearest earlier stage): two large stages would otherwise give a number of
/// links that grows with the square of the file.
const MAX_STAGE_NEEDS: usize = 50_000;

/// The tag of a reference to another job's key.
const REFERENCE: &str = "!reference";

/// An input interpolation: `$[[ inputs.env ]]`, `$[[ inputs.env | expand_vars ]]`.
static INPUT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\$\[\[(.*?)\]\]").ok());

/// The input an interpolation reads.
static INPUT_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\binputs(?:\.[A-Za-z_][A-Za-z0-9_-]*)+").ok());

/// What is left of [`MAX_TEMPLATE_WORK`], and whether some work was refused.
struct Work {
    left: u32,
    cut: bool,
}

impl Work {
    fn new() -> Self {
        Self {
            left: MAX_TEMPLATE_WORK,
            cut: false,
        }
    }

    /// Spends one unit: `false` (and the cut recorded) when none is left.
    fn spend(&mut self) -> bool {
        if self.left == 0 {
            self.cut = true;
            return false;
        }
        self.left -= 1;
        true
    }
}

/// Text as people read it: each `$[[ inputs.x ]]` becomes `per inputs.x`.
fn readable_text(text: &str) -> String {
    readable(text, INPUT.as_ref(), INPUT_PATH.as_ref())
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    for file in input.files_of(&[FileKind::GitLabCi]) {
        let path: &str = &file.path;
        let docs = match yaml::parse(&file.text) {
            Ok(docs) => docs,
            Err(e) => {
                facts
                    .notes
                    .push(unreadable(path, e.line, "gitlab-ci.pipeline", "YAML"));
                continue;
            }
        };
        // A first document that holds `spec` declares the inputs: the pipeline is the next one.
        let header = docs.first().is_some_and(|d| d.get("spec").is_some());
        let Some(root) = docs.get(usize::from(header)).filter(|d| d.is_map()) else {
            continue;
        };
        pipeline(path, root, facts);
    }
}

fn pipeline(path: &str, root: &Node, facts: &mut Facts) {
    let workflow = root.get("workflow");
    let name_entry = workflow.and_then(|w| w.entry("name"));
    let name = name_entry
        .and_then(|e| e.value.as_str())
        .map_or_else(|| ".gitlab-ci.yml".to_owned(), readable_text);
    let stages = stages(root);
    let mut work = Work::new();
    // The jobs: top-level mappings that are neither keywords nor hidden.
    let jobs: Vec<(&Entry, &str, Arc<Node>)> = root
        .entries()
        .iter()
        .filter_map(|e| {
            let key = e.key_str()?;
            (e.value.is_map() && !KEYWORDS.contains(&key) && !key.starts_with('.')).then(|| {
                (
                    e,
                    key,
                    resolved(root, &e.value, 0, &mut vec![key.to_owned()], &mut work),
                )
            })
        })
        .collect();
    let stage_of = |job: &Node| -> Option<usize> {
        let stage = job.get_str("stage").map_or(DEFAULT_STAGE, str::trim);
        stages.iter().position(|s| s == stage)
    };
    let placed: Vec<Option<usize>> = jobs.iter().map(|(_, _, job)| stage_of(job)).collect();
    let mut triggers: Vec<Trigger> = Vec::new();
    if let Some(rules) = workflow.and_then(|w| w.get("rules")) {
        rule_triggers(path, rules, &mut triggers);
    }
    let mut job_facts = Vec::new();
    let (mut stage_needs, mut stage_needs_cut) = (0_usize, false);
    for (i, (entry, key, job)) in jobs.iter().enumerate() {
        if let Some(rules) = job.get("rules") {
            rule_triggers(path, rules, &mut triggers);
        }
        if let Some(only) = job.get("only") {
            only_triggers(path, only, &mut triggers);
        }
        let needs = if let Some(n) = job.get("needs") {
            needs_of(n)
        } else {
            let earlier = earlier_stage_jobs(&jobs, &placed, placed.get(i).copied().flatten());
            if stage_needs + earlier.len() > MAX_STAGE_NEEDS {
                stage_needs_cut = true;
                Vec::new()
            } else {
                stage_needs += earlier.len();
                earlier
            }
        };
        let environment = job
            .get("environment")
            .and_then(|e| {
                if e.is_map() {
                    e.get_str("name")
                } else {
                    e.as_str()
                }
            })
            .map(|e| Arc::from(readable_text(e.trim()).as_str()));
        let manual = job.get_str("when") == Some("manual")
            || job.get("rules").is_some_and(|r| {
                r.items()
                    .iter()
                    .any(|i| i.get_str("when") == Some("manual"))
            });
        let job_name = readable_text(key);
        job_facts.push(JobFact {
            key: Arc::from(*key),
            name: Arc::from(job_name.as_str()),
            needs,
            environment,
            manual,
            steps: steps(path, root, &job_name, job, &mut work),
            evidence: evidence(
                path,
                entry.lines(),
                "gitlab-ci.job",
                &format!("job \"{job_name}\""),
                Confidence::Exact,
            ),
        });
    }
    if triggers.is_empty() {
        // Without rules, GitLab runs a pipeline for every push.
        triggers.push(trigger(
            path,
            TriggerKind::Push,
            None,
            (root.first, root.first),
            "every push (no rules)",
        ));
    }
    if let Some(include) = root.entry("include") {
        facts.notes.push(include_note(path, include));
    }
    if work.cut {
        facts.notes.push(limit_note(
            path,
            root,
            "gitlab-ci.extends",
            "extends",
            format!(
                "The templates of {path} (extends and !reference) were applied in part: \
                 following all of them is more than the {MAX_TEMPLATE_WORK} steps the detector \
                 takes, so some jobs may lack keys their templates set."
            ),
        ));
    }
    if stage_needs_cut {
        facts.notes.push(limit_note(
            path,
            root,
            "gitlab-ci.stages",
            "stages",
            format!(
                "The order of the stages of {path} is drawn as {stage_needs} links between jobs: \
                 more would pass the limit of {MAX_STAGE_NEEDS}, so some jobs show no job they \
                 wait for."
            ),
        ));
    }
    let proof = match name_entry {
        Some(n) => evidence(
            path,
            n.lines(),
            "gitlab-ci.pipeline",
            &format!("pipeline \"{name}\""),
            Confidence::Exact,
        ),
        None => evidence(
            path,
            (root.first, root.last),
            "gitlab-ci.pipeline",
            &format!("pipeline \"{name}\""),
            Confidence::Exact,
        ),
    };
    facts.pipelines.push(PipelineFact {
        system: PipelineSystem::GitLabCi,
        path: Arc::from(path),
        name: Arc::from(name.as_str()),
        triggers,
        jobs: job_facts,
        evidence: proof,
    });
}

/// The stages in order: `.pre`, those of `stages` (GitLab's own when it is missing), `.post`.
fn stages(root: &Node) -> Vec<String> {
    let declared: Vec<String> = match root.get("stages") {
        Some(s) => s
            .items()
            .iter()
            .filter_map(|i| i.as_str())
            .map(|s| s.trim().to_owned())
            .collect(),
        None => DEFAULT_STAGES.iter().map(|s| (*s).to_owned()).collect(),
    };
    let mut out = vec![".pre".to_owned()];
    out.extend(declared.into_iter().filter(|s| s != ".pre" && s != ".post"));
    out.push(".post".to_owned());
    out
}

/// The keys of the jobs of the nearest stage before `stage` that has jobs, in file order.
fn earlier_stage_jobs(
    jobs: &[(&Entry, &str, Arc<Node>)],
    placed: &[Option<usize>],
    stage: Option<usize>,
) -> Vec<Arc<str>> {
    let Some(stage) = stage else {
        return Vec::new();
    };
    let Some(earlier) = placed.iter().flatten().filter(|s| **s < stage).max() else {
        return Vec::new();
    };
    jobs.iter()
        .zip(placed)
        .filter(|(_, s)| **s == Some(*earlier))
        .map(|((_, key, _), _)| Arc::from(*key))
        .collect()
}

/// The jobs `needs` names: a job's key, or `{ job: <key> }`.
fn needs_of(needs: &Node) -> Vec<Arc<str>> {
    needs
        .items()
        .iter()
        .filter_map(|n| n.as_str().or_else(|| n.get_str("job")))
        .map(|k| Arc::from(k.trim()))
        .collect()
}

/// A job with its templates applied: its own keys first, then those of each name of `extends`,
/// the last name listed first, each template read with its own `extends`.
fn resolved(
    root: &Node,
    job: &Arc<Node>,
    depth: usize,
    chain: &mut Vec<String>,
    work: &mut Work,
) -> Arc<Node> {
    let names: Vec<String> = match job.get("extends") {
        Some(e) if e.is_seq() => e
            .items()
            .iter()
            .filter_map(|i| i.as_str())
            .map(|s| s.trim().to_owned())
            .collect(),
        Some(e) => e
            .as_str()
            .map(|s| s.trim().to_owned())
            .into_iter()
            .collect(),
        None => Vec::new(),
    };
    let mut out = Arc::clone(job);
    for name in names.iter().rev() {
        if depth >= MAX_EXTENDS || chain.contains(name) || !work.spend() {
            continue;
        }
        let Some(template) = root.get(name).filter(|t| t.is_map()) else {
            continue;
        };
        chain.push(name.clone());
        let template = resolved(root, template, depth + 1, chain, work);
        chain.pop();
        out = merge(&out, &template, work);
    }
    out
}

/// `over` with the keys of `under` it does not set; two mappings merge key by key, anything else
/// keeps `over`'s value. Each entry of either mapping spends one unit of `work`; with none left,
/// `over` stays as it is.
fn merge(over: &Arc<Node>, under: &Arc<Node>, work: &mut Work) -> Arc<Node> {
    if !over.is_map() || !under.is_map() {
        return Arc::clone(over);
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(over.entries().len());
    for e in over.entries() {
        if !work.spend() {
            return Arc::clone(over);
        }
        let merged = match (e.key_str(), e.value.is_map()) {
            (Some(key), true) => under.get(key).map(|below| Entry {
                key: Arc::clone(&e.key),
                value: merge(&e.value, below, work),
            }),
            _ => None,
        };
        entries.push(merged.unwrap_or_else(|| e.clone()));
    }
    for e in under.entries() {
        if !work.spend() {
            return Arc::clone(over);
        }
        if e.key_str().is_some_and(|k| over.get(k).is_none()) {
            entries.push(e.clone());
        }
    }
    Arc::new(Node {
        value: Value::Map(entries),
        first: over.first,
        last: over.last,
        tag: over.tag.clone(),
    })
}

/// What a `!reference [<job>, <key>, ...]` stands for: that key of that job (its templates
/// applied), one hop deep.
fn reference(root: &Node, node: &Node, work: &mut Work) -> Option<Arc<Node>> {
    let mut path = node.items().iter().map(|i| i.as_str().map(str::trim));
    let job = path.next()??;
    let mut target = resolved(root, root.get(job)?, 0, &mut vec![job.to_owned()], work);
    for key in path {
        let next = Arc::clone(target.get(key?)?);
        target = next;
    }
    Some(target)
}

fn is_reference(node: &Node) -> bool {
    node.tag.as_deref() == Some(REFERENCE)
}

/// The commands of a job's `script`, each with its node: a `!reference` stands for the list or
/// the command it names (a reference inside it is not followed, and its own items are never
/// commands).
fn commands(root: &Node, script: &Arc<Node>, work: &mut Work) -> Vec<Arc<Node>> {
    let script = if is_reference(script) {
        match reference(root, script, work) {
            Some(target) if !is_reference(&target) => target,
            _ => return Vec::new(),
        }
    } else {
        Arc::clone(script)
    };
    if !script.is_seq() {
        let command = script.as_str().is_some();
        return if command { vec![script] } else { Vec::new() };
    }
    let mut out = Vec::new();
    for item in script.items() {
        if !is_reference(item) {
            out.push(Arc::clone(item));
            continue;
        }
        let Some(target) = reference(root, item, work).filter(|t| !is_reference(t)) else {
            continue;
        };
        if target.is_seq() {
            out.extend(target.items().iter().filter(|i| !is_reference(i)).cloned());
        } else {
            out.push(target);
        }
    }
    out
}

/// The recognised steps of a job's `script`.
fn steps(path: &str, root: &Node, job: &str, node: &Node, work: &mut Work) -> Vec<StepFact> {
    let Some(script) = node.get("script") else {
        return Vec::new();
    };
    commands(root, script, work)
        .iter()
        .enumerate()
        .filter_map(|(i, command)| {
            let (kind, text) = run_kind(command.as_str()?)?;
            Some(StepFact {
                kind,
                artifact: None,
                evidence: evidence(
                    path,
                    (command.first, command.last),
                    "gitlab-ci.step",
                    &format!("{job}.script[{i}] runs {text}"),
                    Confidence::Exact,
                ),
                text: Arc::from(text),
            })
        })
        .collect()
}

/// The triggers `rules` name with their `if` conditions (a rule with `when: never` excludes and
/// names none).
fn rule_triggers(path: &str, rules: &Node, out: &mut Vec<Trigger>) {
    for rule in rules.items() {
        if rule.get_str("when") == Some("never") {
            continue;
        }
        let Some(condition) = rule.get_str("if") else {
            continue;
        };
        let lines = rule
            .entry("if")
            .map_or((rule.first, rule.last), Entry::lines);
        for (kind, detail) in condition_triggers(condition) {
            push_trigger(out, trigger(path, kind, detail, lines, condition.trim()));
        }
    }
}

/// What an `if` condition starts the pipeline on.
fn condition_triggers(condition: &str) -> Vec<(TriggerKind, Option<String>)> {
    let mut out = Vec::new();
    for (source, kind) in [
        ("merge_request_event", TriggerKind::PullRequest),
        ("push", TriggerKind::Push),
        ("schedule", TriggerKind::Schedule),
        ("web", TriggerKind::Manual),
        ("parent_pipeline", TriggerKind::WorkflowCall),
        ("pipeline", TriggerKind::WorkflowCall),
    ] {
        if condition.contains("$CI_PIPELINE_SOURCE")
            && (condition.contains(&format!("\"{source}\""))
                || condition.contains(&format!("'{source}'")))
        {
            out.push((kind, None));
        }
    }
    if condition.contains("$CI_MERGE_REQUEST_IID") || condition.contains("$CI_MERGE_REQUEST_ID") {
        out.push((TriggerKind::PullRequest, None));
    }
    if condition.contains("$CI_COMMIT_TAG")
        && !condition.contains("!$CI_COMMIT_TAG")
        && !condition.contains("$CI_COMMIT_TAG == null")
    {
        out.push((TriggerKind::Tag, None));
    }
    for variable in ["$CI_COMMIT_BRANCH", "$CI_COMMIT_REF_NAME"] {
        let Some(at) = condition.find(variable) else {
            continue;
        };
        let rest = condition
            .get(at + variable.len()..)
            .unwrap_or("")
            .trim_start();
        let Some(value) = rest.strip_prefix("==").map(str::trim_start) else {
            continue;
        };
        let branch = if value.starts_with("$CI_DEFAULT_BRANCH") {
            Some("default branch".to_owned())
        } else {
            value
                .strip_prefix('"')
                .and_then(|v| v.split('"').next())
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.split('\'').next()))
                .map(str::to_owned)
        };
        out.push((TriggerKind::Push, branch));
    }
    out
}

/// The triggers of `only` (a list of refs, or `{ refs: [...] }`).
fn only_triggers(path: &str, only: &Node, out: &mut Vec<Trigger>) {
    let refs = if only.is_map() {
        only.get("refs").map(|r| r.items()).unwrap_or_default()
    } else {
        only.items()
    };
    for item in refs {
        let Some(name) = item.as_str().map(str::trim) else {
            continue;
        };
        let (kind, detail) = match name {
            "tags" => (TriggerKind::Tag, None),
            "merge_requests" => (TriggerKind::PullRequest, None),
            "schedules" => (TriggerKind::Schedule, None),
            "web" => (TriggerKind::Manual, None),
            "branches" | "pushes" => (TriggerKind::Push, None),
            "pipelines" => (TriggerKind::WorkflowCall, None),
            "api" | "triggers" | "external" | "chat" | "external_pull_requests" => {
                (TriggerKind::Other, Some(name.to_owned()))
            }
            branch => (TriggerKind::Push, Some(branch.to_owned())),
        };
        let matched = format!("only {name}");
        push_trigger(
            out,
            trigger(path, kind, detail, (item.first, item.last), &matched),
        );
    }
}

/// Adds `t` unless a trigger of its kind and detail is there.
fn push_trigger(out: &mut Vec<Trigger>, t: Trigger) {
    if !out.iter().any(|o| o.kind == t.kind && o.detail == t.detail) {
        out.push(t);
    }
}

fn trigger(
    path: &str,
    kind: TriggerKind,
    detail: Option<String>,
    lines: (u32, u32),
    matched: &str,
) -> Trigger {
    Trigger {
        kind,
        detail: detail.map(Arc::from),
        evidence: evidence(path, lines, "gitlab-ci.trigger", matched, Confidence::Exact),
    }
}

/// A coverage note that a limit of the detector cut what it read of the pipeline.
fn limit_note(path: &str, root: &Node, rule: &str, matched: &str, text: String) -> Note {
    Note {
        kind: NoteKind::Coverage,
        text: Arc::from(text),
        about: Vec::new(),
        evidence: vec![evidence(
            path,
            (root.first, root.last),
            rule,
            matched,
            Confidence::Exact,
        )],
    }
}

/// The note that `include` is not followed: how many entries it has, never their addresses.
fn include_note(path: &str, include: &Entry) -> Note {
    let count = match &include.value.value {
        Value::Seq(items) => items.len(),
        _ => 1,
    };
    Note {
        kind: NoteKind::Coverage,
        text: Arc::from(format!(
            "{path} includes {count} more configuration {}, which {} not read.",
            if count == 1 { "file" } else { "files" },
            if count == 1 { "is" } else { "are" },
        )),
        about: Vec::new(),
        evidence: vec![evidence(
            path,
            include.lines(),
            "gitlab-ci.include",
            &format!("include ({count})"),
            Confidence::Exact,
        )],
    }
}

#[cfg(test)]
#[path = "gitlab_ci_tests.rs"]
mod tests;
