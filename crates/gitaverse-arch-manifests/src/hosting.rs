//! The hosting detector: `fly.toml`, `vercel.json`, `netlify.toml` and `render.yaml` name the
//! platform (and region) a directory deploys to.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Evidence, Facts, HostingFact};
use serde_json::Value;

use crate::common::{Input, evidence, unreadable};
use crate::files::{FileKind, classify};
use crate::paths::dir_of;
use crate::{json_doc, toml_doc, yaml};

/// The detector's name.
pub(crate) const NAME: &str = "hosting";

/// The files of the detector.
pub(crate) const KINDS: [FileKind; 4] = [
    FileKind::FlyToml,
    FileKind::VercelJson,
    FileKind::NetlifyToml,
    FileKind::RenderYaml,
];

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    for file in input.files_of(&KINDS) {
        let path: &str = &file.path;
        let found = match classify(path) {
            Some(FileKind::FlyToml) => fly(path, &file.text),
            Some(FileKind::VercelJson) => vercel(path, &file.text),
            Some(FileKind::NetlifyToml) => netlify(path, &file.text),
            Some(FileKind::RenderYaml) => render(path, &file.text),
            _ => continue,
        };
        match found {
            Ok((platform, region, evidence)) => facts.hosting.push(HostingFact {
                platform: Arc::from(platform),
                region: region.map(Arc::from),
                root: Arc::from(dir_of(path)),
                environment: None,
                evidence,
            }),
            Err(note) => facts.notes.push(note),
        }
    }
}

type Found = Result<(&'static str, Option<String>, Evidence), gitaverse_arch_model::Note>;

fn fly(path: &str, text: &str) -> Found {
    let root =
        toml_doc::parse(text).map_err(|e| unreadable(path, e.line, "hosting.fly", "TOML"))?;
    let region = root.get_str("primary_region").map(str::to_owned);
    let proof = match root.get("app") {
        Some(app) => evidence(
            path,
            (app.key_line, app.last),
            "hosting.fly",
            &format!("app \"{}\"", app.as_str().unwrap_or("")),
            Confidence::Exact,
        ),
        None => evidence(
            path,
            (1, root.last),
            "hosting.fly",
            "fly.toml",
            Confidence::Exact,
        ),
    };
    Ok(("Fly.io", region, proof))
}

fn vercel(path: &str, text: &str) -> Found {
    let doc =
        json_doc::parse(text).map_err(|e| unreadable(path, e.line, "hosting.vercel", "JSON"))?;
    let region = doc
        .value
        .get("regions")
        .and_then(|r| r.get(0))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let proof = evidence(
        path,
        doc.lines_or_parent(&[]),
        "hosting.vercel",
        "vercel.json",
        Confidence::Exact,
    );
    Ok(("Vercel", region, proof))
}

fn netlify(path: &str, text: &str) -> Found {
    let root =
        toml_doc::parse(text).map_err(|e| unreadable(path, e.line, "hosting.netlify", "TOML"))?;
    let proof = match root.get("build") {
        Some(build) => evidence(
            path,
            (build.key_line, build.last),
            "hosting.netlify",
            "netlify.toml build",
            Confidence::Exact,
        ),
        None => evidence(
            path,
            (1, root.last),
            "hosting.netlify",
            "netlify.toml",
            Confidence::Exact,
        ),
    };
    Ok(("Netlify", None, proof))
}

fn render(path: &str, text: &str) -> Found {
    let docs = yaml::parse(text).map_err(|e| unreadable(path, e.line, "hosting.render", "YAML"))?;
    let root = docs.first();
    let services = root.and_then(|r| r.entry("services"));
    let region = services.and_then(|s| {
        s.value
            .items()
            .iter()
            .find_map(|svc| svc.get_str("region"))
            .map(str::to_owned)
    });
    let proof = match services {
        Some(s) => evidence(
            path,
            s.lines(),
            "hosting.render",
            "render.yaml services",
            Confidence::Exact,
        ),
        None => evidence(
            path,
            root.map_or((1, 1), |r| (r.first, r.last)),
            "hosting.render",
            "render.yaml",
            Confidence::Exact,
        ),
    };
    Ok(("Render", region, proof))
}
