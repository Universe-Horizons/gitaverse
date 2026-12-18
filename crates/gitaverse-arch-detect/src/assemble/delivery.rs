//! Rule 5 (hosting files), rule 6 (pipelines), rule 7 (actors) and rule 9 (the deploy flows).

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_arch_code::product_of_host;
use gitaverse_arch_model::{
    Actor, ActorKind, Confidence, ContainerKind, Deployment, ElementId, EntrypointKind, Evidence,
    Facts, Flow, FlowKind, FlowStep, Gate, Job, JobKind, NoteKind, Origin, Pipeline, RelationKind,
    StepKind, TriggerKind,
};

use super::containers::registry_host;
use super::{Builder, note};

/// The environment a hosting file deploys to when it names none.
const DEFAULT_HOSTED_ENV: &str = "production";

/// A hosting file names an environment and places the containers of its directory there.
pub(crate) fn hosting(b: &mut Builder, facts: &Facts) {
    for h in &facts.hosting {
        let env_name = h.environment.as_deref().unwrap_or(DEFAULT_HOSTED_ENV);
        let env = b.environment(env_name, h.evidence.clone());
        let mut placed = b.places.containers_at(&h.root);
        if placed.is_empty() {
            placed = b.places.containers_of(&h.evidence.path);
        }
        if placed.is_empty() {
            // The environment, when the fact names one: one file may deploy a folder to
            // several (a Terraform module that each environment calls).
            let to = match &h.environment {
                Some(e) => format!("{} in {}", h.platform, super::env_name(e)),
                None => h.platform.to_string(),
            };
            b.notes.push(note(
                NoteKind::Missing,
                format!(
                    "{} deploys {} to {to}, where no deployable was found.",
                    h.evidence.path,
                    if h.root.is_empty() { "." } else { &h.root },
                ),
                vec![env.clone()],
                vec![h.evidence.clone()],
            ));
        }
        for id in placed {
            b.deploy(
                &env,
                &id,
                Deployment {
                    element: id.clone(),
                    platform: Some(Arc::clone(&h.platform)),
                    region: h.region.clone(),
                    detail: None,
                    evidence: vec![h.evidence.clone()],
                    confidence: Confidence::Exact,
                },
            );
        }
    }
}

/// The kind of a job: from its recognised steps, `Deploy` when it names an environment.
fn job_kind(steps: &[JobKind], environment: bool) -> JobKind {
    if environment || steps.contains(&JobKind::Deploy) {
        JobKind::Deploy
    } else if steps.contains(&JobKind::Publish) {
        JobKind::Publish
    } else if steps.contains(&JobKind::Build) {
        JobKind::Build
    } else if steps.contains(&JobKind::Check) {
        JobKind::Check
    } else {
        JobKind::Other
    }
}

/// Rule 6: one pipeline per workflow file, its jobs in `needs` order with their kind,
/// environment and gate; an image a step publishes to a known registry links the job to it.
pub(crate) fn pipelines(b: &mut Builder, facts: &Facts) {
    let mut approvals: BTreeSet<ElementId> = BTreeSet::new();
    let mut approval_evidence: Vec<Evidence> = Vec::new();
    for p in &facts.pipelines {
        let id = ElementId::pipeline(&p.path);
        let keys: BTreeSet<&str> = p.jobs.iter().map(|j| j.key.as_ref()).collect();
        let mut jobs = Vec::new();
        for j in &p.jobs {
            let job_id = ElementId::job(&p.path, &j.key);
            let environment = j
                .environment
                .as_ref()
                .map(|e| b.environment(e, j.evidence.clone()));
            let gate = if j.manual {
                Some(Gate::ManualTrigger)
            } else if environment.is_some() {
                Some(Gate::EnvironmentApproval)
            } else {
                None
            };
            if gate == Some(Gate::EnvironmentApproval)
                && let Some(env) = &environment
            {
                approvals.insert(env.clone());
                approval_evidence.push(j.evidence.clone());
            }
            let kinds: Vec<JobKind> = j.steps.iter().map(|s| s.kind).collect();
            for s in &j.steps {
                let Some(image) = &s.artifact else {
                    continue;
                };
                let Some(product) = registry_host(image).and_then(product_of_host) else {
                    continue;
                };
                let to = super::links::external(
                    b,
                    &product.id,
                    &product.name,
                    product.category,
                    &s.evidence,
                );
                b.relate(
                    &job_id,
                    &to,
                    RelationKind::Builds,
                    None,
                    "pushes image",
                    None,
                    s.evidence.clone(),
                );
            }
            jobs.push(Job {
                id: job_id,
                name: Arc::clone(&j.name),
                kind: job_kind(&kinds, environment.is_some()),
                needs: j
                    .needs
                    .iter()
                    .filter(|n| keys.contains(n.as_ref()))
                    .map(|n| ElementId::job(&p.path, n))
                    .collect(),
                environment,
                gate,
                artifacts: j.steps.iter().filter_map(|s| s.artifact.clone()).collect(),
                steps: j.steps.iter().map(|s| Arc::clone(&s.text)).collect(),
                evidence: vec![j.evidence.clone()],
            });
        }
        let pipeline = b.pipelines.entry(id.clone()).or_insert_with(|| Pipeline {
            id: id.clone(),
            name: Arc::clone(&p.name),
            system: p.system,
            path: Arc::clone(&p.path),
            triggers: Vec::new(),
            jobs: Vec::new(),
            evidence: Vec::new(),
            note: None,
        });
        pipeline.triggers.extend(p.triggers.iter().cloned());
        pipeline.jobs.extend(jobs);
        pipeline.evidence.push(p.evidence.clone());
    }
    if !approvals.is_empty() {
        let names: Vec<String> = approvals
            .iter()
            .filter_map(|id| b.environments.get(id).map(|e| e.name.to_string()))
            .collect();
        let what = match names.as_slice() {
            [one] => format!("the environment {one}"),
            [init @ .., last] => format!("the environments {} and {last}", init.join(", ")),
            [] => "the environments".to_owned(),
        };
        b.notes.push(note(
            NoteKind::Missing,
            format!(
                "Approval rules of {what} are kept by the hosting service, not in these files."
            ),
            approvals.into_iter().collect(),
            approval_evidence,
        ));
    }
}

/// The actor of a trigger kind, with the label of its link to the pipeline.
fn trigger_actor(kind: TriggerKind) -> Option<(ActorKind, &'static str)> {
    match kind {
        TriggerKind::Push => Some((ActorKind::Developer, "push")),
        TriggerKind::PullRequest => Some((ActorKind::Developer, "pull request")),
        TriggerKind::Tag => Some((ActorKind::Developer, "tag")),
        TriggerKind::Release => Some((ActorKind::Developer, "release")),
        TriggerKind::Manual => Some((ActorKind::Operator, "runs by hand")),
        TriggerKind::Schedule => Some((ActorKind::Scheduler, "schedule")),
        TriggerKind::WorkflowCall | TriggerKind::Other => None,
    }
}

fn actor_name(kind: ActorKind) -> &'static str {
    match kind {
        ActorKind::Person => "User",
        ActorKind::Developer => "Developer",
        ActorKind::Operator => "Operator",
        ActorKind::Scheduler => "Scheduler",
    }
}

fn actor(b: &mut Builder, kind: ActorKind, evidence: Option<&Evidence>) -> ElementId {
    let id = ElementId::actor(kind.role());
    let a = b.actors.entry(id.clone()).or_insert_with(|| Actor {
        id: id.clone(),
        name: Arc::from(actor_name(kind)),
        kind,
        evidence: Vec::new(),
        confidence: Confidence::Exact,
        note: None,
    });
    if let Some(e) = evidence {
        a.evidence.push(e.clone());
    }
    id
}

/// Rule 7: the developer, operator and scheduler from the pipelines' triggers; a user (a guess)
/// when a web app or an API with HTTP entry points exists.
pub(crate) fn actors(b: &mut Builder, facts: &Facts) {
    for p in &facts.pipelines {
        let pipe = ElementId::pipeline(&p.path);
        for t in &p.triggers {
            let Some((kind, label)) = trigger_actor(t.kind) else {
                continue;
            };
            let id = actor(b, kind, Some(&t.evidence));
            b.relate(
                &id,
                &pipe,
                RelationKind::Triggers,
                None,
                label,
                None,
                t.evidence.clone(),
            );
        }
    }
    let mut used: Vec<(ElementId, &'static str, Vec<Evidence>)> = Vec::new();
    for c in b.containers.values() {
        let http: Vec<Evidence> = c
            .entrypoints
            .iter()
            .filter(|e| matches!(e.kind, EntrypointKind::Http))
            .map(|e| e.evidence.clone())
            .collect();
        if c.kind == ContainerKind::WebApp {
            let evidence = if http.is_empty() {
                c.evidence.iter().take(1).cloned().collect()
            } else {
                http
            };
            used.push((c.id.clone(), "uses", evidence));
        } else if c.kind == ContainerKind::Api && !http.is_empty() {
            used.push((c.id.clone(), "HTTP", http));
        }
    }
    if used.is_empty() {
        return;
    }
    let user = actor(b, ActorKind::Person, None);
    b.fixed_confidence.insert(user.clone(), Confidence::Guess);
    if let Some(a) = b.actors.get_mut(&user) {
        a.confidence = Confidence::Guess;
        a.note = Some(Arc::from(
            "A guess: a web app or an HTTP API suggests that people use it.",
        ));
    }
    for (to, label, evidence) in used {
        let mut rel = None;
        for e in evidence {
            rel = Some(b.relate(&user, &to, RelationKind::Uses, None, label, None, e));
        }
        if let Some(r) = rel {
            b.fixed_confidence.insert(r, Confidence::Guess);
        }
    }
}

/// The jobs of `p` in `needs` order (a job after every job it needs; ties by id).
fn in_order(p: &Pipeline) -> Vec<&Job> {
    let mut done: BTreeSet<&ElementId> = BTreeSet::new();
    let mut out: Vec<&Job> = Vec::new();
    let mut rest: Vec<&Job> = p.jobs.iter().collect();
    rest.sort_by(|a, c| a.id.cmp(&c.id));
    while !rest.is_empty() {
        let ready = rest
            .iter()
            .position(|j| j.needs.iter().all(|n| done.contains(n)))
            .unwrap_or(0);
        let job = rest.remove(ready);
        done.insert(&job.id);
        out.push(job);
    }
    out
}

/// Rule 9: one deploy flow per pipeline that deploys: its trigger, its jobs in order and the
/// environments they deploy to.
pub(crate) fn deploy_flows(b: &mut Builder) {
    let mut flows = Vec::new();
    for p in b.pipelines.values() {
        if !p.jobs.iter().any(|j| j.kind == JobKind::Deploy) {
            continue;
        }
        let jobs = in_order(p);
        let mut participants: Vec<ElementId> = Vec::new();
        let mut steps: Vec<FlowStep> = Vec::new();
        // The first trigger with an actor starts the flow.
        let start = p.triggers.iter().find_map(|t| {
            trigger_actor(t.kind).map(|(kind, label)| (ElementId::actor(kind.role()), label, t))
        });
        if let (Some((actor, label, t)), Some(first)) = (start, jobs.first()) {
            participants.push(actor.clone());
            let message = match &t.detail {
                Some(d) => format!("{label} {d}"),
                None => label.to_owned(),
            };
            steps.push(FlowStep {
                from: actor,
                to: first.id.clone(),
                message: Arc::from(message),
                kind: StepKind::Request,
                evidence: vec![t.evidence.clone()],
            });
        }
        for j in &jobs {
            participants.push(j.id.clone());
        }
        for j in &jobs {
            for n in &j.needs {
                steps.push(FlowStep {
                    from: n.clone(),
                    to: j.id.clone(),
                    message: Arc::from(format!("then {}", j.name)),
                    kind: StepKind::Async,
                    evidence: j.evidence.clone(),
                });
            }
            if let Some(env) = &j.environment {
                participants.push(env.clone());
                let name = b
                    .environments
                    .get(env)
                    .map_or_else(String::new, |e| e.name.to_string());
                steps.push(FlowStep {
                    from: j.id.clone(),
                    to: env.clone(),
                    message: Arc::from(format!("deploys to {name}")),
                    kind: StepKind::Request,
                    evidence: j.evidence.clone(),
                });
            }
        }
        if steps.is_empty() {
            continue;
        }
        let id = ElementId::flow(&format!("deploy/{}", p.path));
        flows.push(Flow {
            id,
            title: if p.name.to_lowercase().contains("deploy") {
                Arc::clone(&p.name)
            } else {
                Arc::from(format!("Deploy: {}", p.name))
            },
            kind: FlowKind::Deploy,
            participants,
            steps,
            branches: Vec::new(),
            origin: Origin::Detected,
            confidence: Confidence::Exact,
            note: None,
        });
    }
    for f in flows {
        b.flows.insert(f.id.clone(), f);
    }
}
