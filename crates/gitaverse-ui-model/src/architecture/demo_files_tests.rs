//! The demo repository's files: every evidence the demo cites opens on real lines.

use super::*;
use crate::architecture::{ArchModel, Evidence, demo_baseline, demo_model};

/// Every evidence of a model: its parts, relations, flow steps, triggers, entities, config names
/// and what else cites a place. A count of the debug text's `Evidence {` keeps the list whole.
fn all_evidence(m: &ArchModel) -> Vec<Evidence> {
    let mut out: Vec<Evidence> = Vec::new();
    out.extend(m.system.evidence.iter().cloned());
    out.extend(m.actors.iter().flat_map(|x| x.evidence.clone()));
    out.extend(m.externals.iter().flat_map(|x| x.evidence.clone()));
    for c in &m.containers {
        out.extend(c.evidence.clone());
        out.extend(c.entrypoints.iter().map(|e| e.evidence.clone()));
    }
    out.extend(m.components.iter().flat_map(|x| x.evidence.clone()));
    for e in &m.entities {
        out.extend(e.evidence.clone());
        out.extend(e.fields.iter().filter_map(|f| f.evidence.clone()));
    }
    out.extend(m.relations.iter().flat_map(|x| x.evidence.clone()));
    for env in &m.environments {
        out.extend(env.evidence.clone());
        out.extend(env.deployments.iter().flat_map(|d| d.evidence.clone()));
    }
    for p in &m.pipelines {
        out.extend(p.evidence.clone());
        out.extend(p.triggers.iter().map(|t| t.evidence.clone()));
        out.extend(p.jobs.iter().flat_map(|j| j.evidence.clone()));
    }
    for f in &m.flows {
        out.extend(f.steps.iter().flat_map(|s| s.evidence.clone()));
        out.extend(f.branches.iter().flat_map(|b| b.evidence.clone()));
    }
    out.extend(m.config.iter().flat_map(|x| x.evidence.clone()));
    out.extend(m.notes.iter().flat_map(|x| x.evidence.clone()));
    out
}

fn counted(m: &ArchModel) -> usize {
    format!("{m:?}").matches("Evidence {").count()
}

/// The word an evidence's `matched` names, to look for in its cited lines (lower case), where
/// the text says one.
fn needle(matched: &str) -> Option<String> {
    let after = |p: &str| matched.strip_prefix(p).map(|r| r.trim().to_lowercase());
    if let Some(r) = matched.strip_prefix("compose service \"") {
        return r.split('"').next().map(str::to_lowercase);
    }
    if let Some(r) = after("dependency ") {
        return Some(r);
    }
    if let Some(r) = after("environment name ") {
        return Some(r);
    }
    if let Some(r) = after("model ") {
        return Some(format!("model {r}"));
    }
    if let Some(r) = after("job ") {
        return Some(format!("{r}:"));
    }
    if let Some(r) = after("relation ") {
        return Some(format!("{r} "));
    }
    if let Some(r) = after("environment ") {
        return Some(format!("environment: {r}"));
    }
    match matched {
        "route" => Some(String::new()),
        "webhook signature check" => Some("signature".to_owned()),
        "import of the S3 client" => Some("s3client".to_owned()),
        "datasource postgresql" => Some("datasource".to_owned()),
        "trigger: pull request" => Some("pull_request".to_owned()),
        "trigger: by hand" => Some("workflow_dispatch".to_owned()),
        "push a tag v*" => Some("v*".to_owned()),
        m if m.starts_with("API_URL") || m == "REDIS_URL" => {
            Some(m.split(' ').next().unwrap_or(m).to_lowercase())
        }
        _ => None,
    }
}

fn cited(x: &Excerpt) -> Vec<&str> {
    let skip = usize::try_from(x.cited_start - x.first_line).unwrap();
    x.lines
        .iter()
        .skip(skip)
        .take(usize::try_from(x.cited_lines).unwrap())
        .map(String::as_str)
        .collect()
}

fn check(e: &Evidence, baseline: bool) {
    let span = e.lines.expect("the demo's evidence cites lines");
    let at = format!("{} {}+{} {}", e.path, span.start, span.lines, e.matched);
    let text = demo_file(&e.path, baseline).unwrap_or_else(|| panic!("{at}: no file"));
    let total = u32::try_from(text.lines().count()).unwrap();
    assert!(
        span.start >= 1 && span.start + span.lines - 1 <= total,
        "{at}: the file has {total} lines"
    );
    let x = demo_excerpt(&e.path, span.start, span.lines, baseline)
        .unwrap_or_else(|| panic!("{at}: no excerpt"));
    assert_eq!(
        (x.cited_start, x.cited_lines),
        (span.start, span.lines),
        "{at}"
    );
    let lines = cited(&x);
    assert!(
        lines.iter().all(|l| !l.trim().is_empty()),
        "{at}: a blank line is cited"
    );
    if let Some(word) = needle(&e.matched) {
        let all = lines.join("\n").to_lowercase();
        assert!(all.contains(&word), "{at}: the lines lack {word:?}:\n{all}");
    }
    assert_eq!(x.masked, e.path.starts_with(".env"), "{at}");
}

#[test]
fn every_evidence_of_the_demo_has_a_ready_excerpt_in_its_files() {
    let m = demo_model();
    let all = all_evidence(&m);
    assert_eq!(all.len(), counted(&m), "the walk misses an evidence");
    assert!(all.len() > 60);
    for e in &all {
        check(e, false);
    }
}

#[test]
fn what_the_baseline_removed_is_read_from_the_baselines_files() {
    let (now, then) = (demo_model(), demo_baseline());
    let all = all_evidence(&then);
    assert_eq!(all.len(), counted(&then));
    let mut removed = 0;
    for e in all.iter().filter(|e| !all_evidence(&now).contains(e)) {
        removed += 1;
        check(e, true);
    }
    // Mailgun and its link.
    assert_eq!(removed, 2);
    let x = demo_excerpt("services/api/package.json", 15, 1, true).unwrap();
    assert!(cited(&x)[0].contains("mailgun.js"));
    let y = demo_excerpt("services/api/package.json", 15, 1, false).unwrap();
    assert!(cited(&y)[0].contains("@sendgrid/mail"));
    assert_ne!(
        demo_file("services/api/package.json", true),
        demo_file("services/api/package.json", false)
    );
    assert_eq!(
        demo_file("docker-compose.yml", true),
        demo_file("docker-compose.yml", false)
    );
}

#[test]
fn the_config_names_cite_the_env_file_one_line_each_names_only() {
    let m = demo_model();
    let text = demo_file(DEMO_ENV_FILE, false).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), m.config.len());
    for (i, key) in m.config.iter().enumerate() {
        assert_eq!(lines[i], format!("{}=", key.name), "line {}", i + 1);
        let e = &key.evidence[0];
        assert_eq!(&*e.path, DEMO_ENV_FILE);
        let span = e.lines.unwrap();
        assert_eq!((span.start as usize, span.lines), (i + 1, 1));
        let x = demo_excerpt(&e.path, span.start, span.lines, false).unwrap();
        assert!(x.masked);
        for l in &x.lines {
            let (name, value) = l.split_once('=').expect("a name and an equals sign");
            assert!(!name.is_empty() && value.is_empty(), "{l}");
        }
    }
}

#[test]
fn the_worker_service_is_lines_13_to_18_of_the_compose_file() {
    let x = demo_excerpt("docker-compose.yml", 13, 6, false).unwrap();
    assert_eq!((x.first_line, x.cited_start, x.cited_lines), (10, 13, 6));
    assert_eq!(x.lines.len(), 12);
    assert_eq!(cited(&x)[0], "  worker:");
    assert!(cited(&x)[3].contains("depends_on") && cited(&x)[3].contains("db"));
    assert!(cited(&x)[3].contains("mq"));
    let redis = demo_excerpt("docker-compose.yml", 22, 2, false).unwrap();
    assert_eq!(cited(&redis), ["  redis:", "    image: redis:7.4"]);
    assert!(!x.masked);
}

#[test]
fn an_excerpt_is_clamped_to_the_file_and_a_stranger_has_none() {
    let x = demo_excerpt("fly.toml", 1, 2, false).unwrap();
    assert_eq!((x.first_line, x.cited_start), (1, 1));
    let last = demo_excerpt("fly.toml", 99, 1, false).unwrap();
    assert!(
        last.cited_start
            <= u32::try_from(demo_file("fly.toml", false).unwrap().lines().count()).unwrap()
    );
    assert_eq!(demo_excerpt("made/up.rs", 1, 1, false), None);
    assert_eq!(demo_file("made/up.rs", true), None);
}

#[test]
fn no_demo_file_holds_a_value_after_a_secret_named_key() {
    let paths = [
        "docker-compose.yml",
        ".env.example",
        ".github/workflows/ci.yml",
        ".github/workflows/deploy.yml",
        "services/api/prisma/schema.prisma",
        "fly.toml",
        "package.json",
        "apps/web/package.json",
        "services/api/package.json",
        "services/worker/package.json",
        "packages/api-client/package.json",
        "packages/db/package.json",
        "packages/types/package.json",
        "tools/test-utils/package.json",
        "services/api/Dockerfile",
        "services/api/src/routes/auth.ts",
        "services/api/src/routes/orders.ts",
        "services/api/src/routes/webhooks.ts",
        "services/worker/src/index.ts",
        "services/worker/src/thumbnails.ts",
    ];
    for baseline in [false, true] {
        for p in paths {
            let text = demo_file(p, baseline).unwrap_or_else(|| panic!("{p}"));
            for l in text.lines() {
                let up = l.to_uppercase();
                for word in ["SECRET", "_KEY", "TOKEN", "PASSWORD"] {
                    if let Some(i) = up.find(word) {
                        let rest = &l[i..];
                        let after_sign = rest.split_once(['=', ':']).map_or("", |(_, v)| v.trim());
                        assert!(
                            after_sign.is_empty() || !rest.contains(['=', ':']),
                            "{p}: a value after a secret-named key: {l}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_stores_image_stands_in_the_lines_its_evidence_cites() {
    let m = demo_model();
    let mut seen = 0;
    for c in &m.containers {
        let Some(image) = &c.image else { continue };
        let e = c
            .evidence
            .first()
            .expect("a container with an image cites a place");
        let span = e.lines.expect("the evidence cites lines");
        let x = demo_excerpt(&e.path, span.start, span.lines, false)
            .unwrap_or_else(|| panic!("{}: no excerpt", e.path));
        let all = cited(&x).join("\n");
        assert!(
            all.contains(image.as_ref() as &str),
            "{}: the cited lines lack the image {image:?}:\n{all}",
            e.path
        );
        seen += 1;
    }
    assert!(seen >= 3, "the demo has stores with an image");
}
