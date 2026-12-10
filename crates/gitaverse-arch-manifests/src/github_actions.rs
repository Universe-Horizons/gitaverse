//! The GitHub Actions detector: workflows, their triggers, jobs and recognised steps, and the
//! names of their environment variables and secrets.

use std::sync::{Arc, LazyLock};

use gitaverse_arch_model::{
    Confidence, EnvNameFact, EnvSource, Facts, JobFact, JobKind, PipelineFact, PipelineSystem,
    StepFact, Trigger, TriggerKind,
};
use regex::Regex;

use crate::common::{Input, evidence, is_env_name, unreadable};
use crate::files::FileKind;
use crate::paths::file_name;
use crate::yaml::{self, Entry, Node};

/// The detector's name.
pub(crate) const NAME: &str = "github-actions";

/// Commands of `run` steps, by what they do.
const COMMANDS: [(JobKind, &str); 18] = [
    (JobKind::Deploy, r"\bkubectl\s+apply\b"),
    (JobKind::Deploy, r"\bhelm\s+upgrade\b"),
    (JobKind::Deploy, r"\bterraform\s+apply\b"),
    (JobKind::Deploy, r"\b(?:flyctl|fly)\s+deploy\b"),
    (JobKind::Deploy, r"\bvercel\s+(?:deploy\b|--prod\b)"),
    (JobKind::Deploy, r"\bgcloud\s+run\s+deploy\b"),
    (JobKind::Deploy, r"\baws\s+(?:[a-z0-9-]+\s+)?deploy\b"),
    (JobKind::Publish, r"\bdocker\s+push\b"),
    (JobKind::Publish, r"\b(?:npm|pnpm|yarn)\s+publish\b"),
    (JobKind::Publish, r"\bcargo\s+publish\b"),
    (JobKind::Build, r"\bcargo\s+build\b"),
    (JobKind::Build, r"\b(?:npm|pnpm|yarn)\s+(?:run\s+)?build\b"),
    (JobKind::Build, r"\bdocker\s+(?:buildx\s+)?build\b"),
    (JobKind::Check, r"\bcargo\s+(?:test|clippy|fmt|nextest)\b"),
    (
        JobKind::Check,
        r"\b(?:npm|pnpm|yarn)\s+(?:run\s+)?(?:test|lint)\b",
    ),
    (JobKind::Check, r"\b(?:pytest|go\s+test)\b"),
    (JobKind::Check, r"\b(?:mvn|mvnw)\s+(?:-\S+\s+)*test\b"),
    (JobKind::Check, r"\b(?:gradle|gradlew)\s+(?:-\S+\s+)*test\b"),
];

/// Actions that deploy (lower case, without the version).
const DEPLOY_ACTIONS: [&str; 18] = [
    "superfly/flyctl-actions",
    "amondnet/vercel-action",
    "azure/webapps-deploy",
    "azure/functions-action",
    "azure/k8s-deploy",
    "azure/static-web-apps-deploy",
    "google-github-actions/deploy-cloudrun",
    "google-github-actions/deploy-appengine",
    "google-github-actions/deploy-cloud-functions",
    "aws-actions/amazon-ecs-deploy-task-definition",
    "aws-actions/aws-cloudformation-github-deploy",
    "actions/deploy-pages",
    "peaceiris/actions-gh-pages",
    "jamesives/github-pages-deploy-action",
    "cloudflare/wrangler-action",
    "cloudflare/pages-action",
    "akhileshns/heroku-deploy",
    "nwtgck/actions-netlify",
];

static COMMAND_PATTERNS: LazyLock<Vec<(JobKind, Regex)>> = LazyLock::new(|| {
    COMMANDS
        .iter()
        .filter_map(|(kind, pattern)| Regex::new(pattern).ok().map(|r| (*kind, r)))
        .collect()
});

static EXPRESSION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\$\{\{(.*?)\}\}").ok());

/// The first context path of an expression (`matrix.os`, `inputs.target`, `github.ref_name`).
static CONTEXT_PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:github|env|vars|job|jobs|steps|runner|secrets|strategy|matrix|needs|inputs)(?:\.[A-Za-z_][A-Za-z0-9_-]*)+",
    )
    .ok()
});

static SECRET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\bsecrets\.([A-Za-z_][A-Za-z0-9_]*)").ok());

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    for file in input.files_of(&[FileKind::Workflow]) {
        let docs = match yaml::parse(&file.text) {
            Ok(docs) => docs,
            Err(e) => {
                facts.notes.push(unreadable(
                    &file.path,
                    e.line,
                    "github-actions.workflow",
                    "YAML",
                ));
                continue;
            }
        };
        let Some(root) = docs.first().filter(|d| d.is_map()) else {
            continue;
        };
        workflow(&file.path, &file.text, root, facts);
    }
}

fn workflow(path: &str, text: &str, root: &Node, facts: &mut Facts) {
    let name = root
        .get_str("name")
        .map_or_else(|| file_name(path).to_owned(), str::to_owned);
    let triggers = root
        .entry("on")
        .map(|on| triggers(path, on))
        .unwrap_or_default();
    let manual = !triggers.is_empty() && triggers.iter().all(|t| t.kind == TriggerKind::Manual);
    let mut jobs = Vec::new();
    let mut job_places: Vec<(u32, u32, Option<Arc<str>>)> = Vec::new();
    let mut envs: Vec<(u32, EnvNameFact)> = Vec::new();
    if let Some(env) = root.get("env") {
        env_names(path, env, "env", None, &mut envs);
    }
    for entry in root.get("jobs").map(|j| j.entries()).unwrap_or_default() {
        let Some(key) = entry.key_str() else {
            continue;
        };
        let job = &entry.value;
        let environment: Option<Arc<str>> = job
            .get("environment")
            .and_then(|e| {
                if e.is_map() {
                    e.get_str("name")
                } else {
                    e.as_str()
                }
            })
            .map(Arc::from);
        let (first, last) = entry.lines();
        job_places.push((first, last, environment.clone()));
        if let Some(env) = job.get("env") {
            env_names(
                path,
                env,
                &format!("jobs.{key}.env"),
                environment.as_ref(),
                &mut envs,
            );
        }
        let mut steps = Vec::new();
        for (i, step) in job
            .get("steps")
            .map(|s| s.items())
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if let Some(env) = step.get("env") {
                let prefix = format!("jobs.{key}.steps[{i}].env");
                env_names(path, env, &prefix, environment.as_ref(), &mut envs);
            }
            if let Some(found) = recognise(path, key, i, step) {
                steps.push(found);
            }
        }
        let needs: Vec<Arc<str>> = match job.get("needs") {
            Some(n) if n.is_seq() => n
                .items()
                .iter()
                .filter_map(|i| i.as_str())
                .map(Arc::from)
                .collect(),
            Some(n) => n.as_str().map(Arc::from).into_iter().collect(),
            None => Vec::new(),
        };
        jobs.push(JobFact {
            key: Arc::from(key),
            name: Arc::from(readable_name(job.get_str("name").unwrap_or(key)).as_str()),
            needs,
            environment,
            manual,
            steps,
            evidence: evidence(
                path,
                (first, last),
                "github-actions.job",
                &format!("jobs.{key}"),
                Confidence::Exact,
            ),
        });
    }
    secrets(path, text, &job_places, &mut envs);
    envs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    let mut seen: Vec<(Arc<str>, Option<Arc<str>>)> = Vec::new();
    for (_, fact) in envs {
        let key = (Arc::clone(&fact.name), fact.variant.clone());
        if !seen.contains(&key) {
            seen.push(key);
            facts.env_names.push(fact);
        }
    }
    let proof = match root.entry("name") {
        Some(n) => evidence(
            path,
            n.lines(),
            "github-actions.workflow",
            &format!("workflow \"{name}\""),
            Confidence::Exact,
        ),
        None => evidence(
            path,
            (root.first, root.last),
            "github-actions.workflow",
            &format!("workflow \"{name}\""),
            Confidence::Exact,
        ),
    };
    facts.pipelines.push(PipelineFact {
        system: PipelineSystem::GitHubActions,
        path: Arc::from(path),
        name: Arc::from(name.as_str()),
        triggers,
        jobs,
        evidence: proof,
    });
}

/// A job's name as people read it: every `${{ expression }}` becomes `per <path>`, the first
/// context path the expression reads (`per expression` when it reads none), so
/// `Linux install (${{ matrix.image }})` is `Linux install (per matrix.image)`. Runs of spaces
/// become one; an unclosed `${{` stays as written.
pub(crate) fn readable_name(name: &str) -> String {
    let (Some(expression), Some(context)) = (EXPRESSION.as_ref(), CONTEXT_PATH.as_ref()) else {
        return name.to_owned();
    };
    let replaced = expression.replace_all(name, |c: &regex::Captures<'_>| {
        let inner = c.get(1).map_or("", |m| m.as_str());
        let path = context.find(inner).map_or("expression", |m| m.as_str());
        format!("per {path}")
    });
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The triggers of `on`: a string, a list of events, or a map of events with filters.
fn triggers(path: &str, on: &Entry) -> Vec<Trigger> {
    let node = &on.value;
    if let Some(event) = node.as_str() {
        return vec![simple(path, event, on.lines())];
    }
    if node.is_seq() {
        return node
            .items()
            .iter()
            .filter_map(|item| Some(simple(path, item.as_str()?, (item.first, item.last))))
            .collect();
    }
    let mut out = Vec::new();
    for entry in node.entries() {
        let Some(event) = entry.key_str() else {
            continue;
        };
        let config = &entry.value;
        match event {
            "push" => {
                let branches = config.entry("branches");
                let tags = config.entry("tags");
                if let Some(b) = branches {
                    out.push(trigger(
                        path,
                        TriggerKind::Push,
                        list(&b.value),
                        b.lines(),
                        "on.push.branches",
                    ));
                }
                if let Some(t) = tags {
                    out.push(trigger(
                        path,
                        TriggerKind::Tag,
                        list(&t.value),
                        t.lines(),
                        "on.push.tags",
                    ));
                }
                if branches.is_none() && tags.is_none() {
                    out.push(trigger(
                        path,
                        TriggerKind::Push,
                        None,
                        entry.lines(),
                        "on.push",
                    ));
                }
            }
            "schedule" => {
                for item in config.items() {
                    if let Some(cron) = item.get_str("cron") {
                        out.push(trigger(
                            path,
                            TriggerKind::Schedule,
                            Some(cron.to_owned()),
                            (item.first, item.last),
                            "on.schedule.cron",
                        ));
                    }
                }
            }
            "pull_request" | "pull_request_target" => {
                let branches = config.get("branches").and_then(|b| list(b));
                out.push(trigger(
                    path,
                    TriggerKind::PullRequest,
                    branches,
                    entry.lines(),
                    &format!("on.{event}"),
                ));
            }
            "release" => {
                let types = config.get("types").and_then(|t| list(t));
                out.push(trigger(
                    path,
                    TriggerKind::Release,
                    types,
                    entry.lines(),
                    "on.release",
                ));
            }
            _ => out.push(simple(path, event, entry.lines())),
        }
    }
    out
}

/// A trigger named by its event alone.
fn simple(path: &str, event: &str, lines: (u32, u32)) -> Trigger {
    let (kind, detail) = match event {
        "push" => (TriggerKind::Push, None),
        "pull_request" | "pull_request_target" => (TriggerKind::PullRequest, None),
        "schedule" => (TriggerKind::Schedule, None),
        "workflow_dispatch" => (TriggerKind::Manual, None),
        "workflow_call" => (TriggerKind::WorkflowCall, None),
        "release" => (TriggerKind::Release, None),
        other => (TriggerKind::Other, Some(other.to_owned())),
    };
    trigger(path, kind, detail, lines, &format!("on.{event}"))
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
        evidence: evidence(
            path,
            lines,
            "github-actions.trigger",
            matched,
            Confidence::Exact,
        ),
    }
}

/// A string or a list of strings, joined with `, `; `None` when empty.
fn list(node: &Node) -> Option<String> {
    let items: Vec<&str> = if node.is_seq() {
        node.items().iter().filter_map(|i| i.as_str()).collect()
    } else {
        node.as_str().into_iter().collect()
    };
    (!items.is_empty()).then(|| items.join(", "))
}

/// The recognised step at `jobs.<job>.steps[<index>]`, if it is one.
fn recognise(path: &str, job: &str, index: usize, step: &Node) -> Option<StepFact> {
    let lines = (step.first, step.last);
    let at = format!("jobs.{job}.steps[{index}]");
    if let Some(run) = step.get_str("run") {
        let (kind, text) = run_kind(run)?;
        return Some(StepFact {
            kind,
            artifact: None,
            evidence: evidence(
                path,
                lines,
                "github-actions.step",
                &format!("{at} runs {text}"),
                Confidence::Exact,
            ),
            text: Arc::from(text),
        });
    }
    let uses = step.get_str("uses")?;
    let action = uses.split('@').next().unwrap_or(uses).trim();
    let lower = action.to_ascii_lowercase();
    let with = step.get("with");
    let (kind, artifact) = match lower.as_str() {
        "docker/build-push-action" => {
            let push = with
                .and_then(|w| w.get_str("push"))
                .is_some_and(|p| !matches!(p.trim(), "" | "false" | "no" | "off"));
            if push {
                let tag = with.and_then(|w| w.get("tags")).and_then(|t| first_tag(t));
                (JobKind::Publish, tag)
            } else {
                (JobKind::Build, None)
            }
        }
        "actions/upload-artifact" => {
            let name = with.and_then(|w| w.get_str("name")).unwrap_or("artifact");
            (JobKind::Publish, Some(name.to_owned()))
        }
        other if DEPLOY_ACTIONS.contains(&other) => (JobKind::Deploy, None),
        _ => return None,
    };
    Some(StepFact {
        kind,
        text: Arc::from(action),
        artifact: artifact.map(Arc::from),
        evidence: evidence(
            path,
            lines,
            "github-actions.step",
            &format!("{at} uses {action}"),
            Confidence::Exact,
        ),
    })
}

/// The first image tag of `tags` (a list, or text split by commas and lines).
fn first_tag(tags: &Node) -> Option<String> {
    let text = if tags.is_seq() {
        tags.items().first()?.as_str()?
    } else {
        tags.as_str()?
    };
    text.split([',', '\n'])
        .map(str::trim)
        .find(|t| !t.is_empty())
        .map(str::to_owned)
}

/// What a `run` script does, from its most telling command (deploy over publish over build over
/// check), and that command.
pub(crate) fn run_kind(script: &str) -> Option<(JobKind, String)> {
    let mut best: Option<(JobKind, String)> = None;
    for line in script.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        for (kind, pattern) in COMMAND_PATTERNS.iter() {
            if best.as_ref().is_some_and(|(k, _)| k >= kind) {
                continue;
            }
            if let Some(m) = pattern.find(line) {
                let text = m.as_str().split_whitespace().collect::<Vec<_>>().join(" ");
                best = Some((*kind, text));
            }
        }
    }
    best
}

/// The keys of an `env:` map, as names (never their values).
fn env_names(
    path: &str,
    env: &Node,
    prefix: &str,
    variant: Option<&Arc<str>>,
    out: &mut Vec<(u32, EnvNameFact)>,
) {
    for entry in env.entries() {
        let Some(name) = entry.key_str().map(str::trim).filter(|n| is_env_name(n)) else {
            continue;
        };
        let (first, _) = entry.lines();
        out.push((
            first,
            EnvNameFact {
                name: Arc::from(name),
                source: EnvSource::Workflow,
                variant: variant.cloned(),
                evidence: evidence(
                    path,
                    (first, first),
                    "github-actions.env",
                    &format!("{prefix}.{name}"),
                    Confidence::Exact,
                ),
            },
        ));
    }
}

/// Every `${{ secrets.NAME }}` of the text outside comments; the environment of the job it is in
/// is its variant.
fn secrets(
    path: &str,
    text: &str,
    jobs: &[(u32, u32, Option<Arc<str>>)],
    out: &mut Vec<(u32, EnvNameFact)>,
) {
    let (Some(expression), Some(secret)) = (EXPRESSION.as_ref(), SECRET.as_ref()) else {
        return;
    };
    for (i, line) in text.split('\n').enumerate() {
        let line_no = u32::try_from(i + 1).unwrap_or(u32::MAX);
        if line.trim_start().starts_with('#') || !line.contains("secrets.") {
            continue;
        }
        let variant = jobs
            .iter()
            .find(|(first, last, _)| (*first..=*last).contains(&line_no))
            .and_then(|(_, _, env)| env.clone());
        for inner in expression.captures_iter(line).filter_map(|c| c.get(1)) {
            for name in secret
                .captures_iter(inner.as_str())
                .filter_map(|c| c.get(1))
            {
                let name = name.as_str();
                out.push((
                    line_no,
                    EnvNameFact {
                        name: Arc::from(name),
                        source: EnvSource::Workflow,
                        variant: variant.clone(),
                        evidence: evidence(
                            path,
                            (line_no, line_no),
                            "github-actions.secret",
                            &format!("secrets.{name}"),
                            Confidence::Exact,
                        ),
                    },
                ));
            }
        }
    }
}

#[cfg(test)]
#[path = "github_actions_tests.rs"]
mod tests;
