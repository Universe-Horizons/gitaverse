//! The `CloudFormation` detector: templates in YAML or JSON, SAM included
//! (`Transform: AWS::Serverless-2016-10-31`).
//!
//! Functions (`AWS::Serverless::Function`, `AWS::Lambda::Function`) are services hosted on AWS
//! Lambda; databases, tables, buckets, queues and topics are uses of the catalogue's products.
//! The short intrinsic tags (`!Ref`, `!Sub`, `!GetAtt`) need no care: the YAML reader keeps a
//! tag beside its value, and a tagged value is never read as a literal.
//!
//! The files it reads are named loosely (`template.yaml`, `*.template.json`, any YAML or JSON
//! file under `cloudformation/` or `cfn/`), so the content decides: a template has a top-level
//! `Resources` map with a `Type` that starts with `AWS::`. A file that is not one adds nothing,
//! and a file that does not parse adds a note only when it holds `AWSTemplateFormatVersion`.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, HostingFact, ServiceFact};
use serde_json::Value as Json;

use crate::common::{Input, evidence, is_env_name, push_unique, unreadable};
use crate::files::{FileKind, cloudformation_named};
use crate::json_doc::{self, JsonDoc};
use crate::paths::{dir_of, join};
use crate::products::{cache_engine, database_engine, infrastructure_use};
use crate::yaml::{self, Entry, Node, Value};

/// The detector's name.
pub(crate) const NAME: &str = "cloudformation";

/// The platform functions run on.
const LAMBDA: &str = "AWS Lambda";

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut held = false;
    for file in input.files_of(&[FileKind::Resources]) {
        let path: &str = &file.path;
        if !cloudformation_named(path) {
            continue;
        }
        let json = std::path::Path::new(path)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        let root = if json {
            json_doc::parse(&file.text)
                .map(|doc| Some(from_json(&doc, &doc.value, &mut Vec::new())))
                .map_err(|e| (e.line, "JSON"))
        } else {
            yaml::parse(&file.text)
                .map(|docs| docs.into_iter().find(|d| d.is_map()))
                .map_err(|e| (e.line, "YAML"))
        };
        let root = match root {
            Ok(Some(root)) => root,
            Ok(None) => continue,
            Err((line, format)) => {
                if file.text.contains("AWSTemplateFormatVersion") {
                    held = true;
                    facts
                        .notes
                        .push(unreadable(path, line, "cloudformation.template", format));
                }
                continue;
            }
        };
        let Some(resources) = root.get("Resources").filter(|r| is_template(r)) else {
            continue;
        };
        held = true;
        template(path, &root, resources, facts);
    }
    if !held && !unread_named(input) {
        facts.not_found.push(Arc::from(NAME));
    }
}

/// A `Resources` map with a resource whose `Type` starts with `AWS::`.
fn is_template(resources: &Node) -> bool {
    resources
        .entries()
        .iter()
        .any(|e| literal(e.value.get("Type")).is_some_and(|t| t.starts_with("AWS::")))
}

/// Whether the tree holds a file the detector's rules name that was not read.
fn unread_named(input: &Input<'_>) -> bool {
    input
        .paths
        .iter()
        .any(|p| cloudformation_named(p) && !input.was_read(p))
}

/// The text of an untagged scalar: a value written as `!Ref X` or `{ "Ref": "X" }` is none.
fn literal(node: Option<&Arc<Node>>) -> Option<&str> {
    node.filter(|n| n.tag.is_none())
        .and_then(|n| n.as_str())
        .map(str::trim)
}

fn template(path: &str, root: &Node, resources: &Node, facts: &mut Facts) {
    let dir = dir_of(path);
    let global_env = root
        .get("Globals")
        .and_then(|g| g.get("Function"))
        .map(|f| variables(f))
        .unwrap_or_default();
    for entry in resources.entries() {
        let Some(id) = entry.key_str() else {
            continue;
        };
        let Some(ty) = literal(entry.value.get("Type")) else {
            continue;
        };
        let properties = entry.value.get("Properties");
        let property = |name: &str| literal(properties.and_then(|p| p.get(name)));
        let matched = format!("Resources.{id} ({ty})");
        let product = match ty {
            "AWS::Serverless::Function" | "AWS::Lambda::Function" => {
                function(path, dir, id, ty, entry, &global_env, facts);
                continue;
            }
            "AWS::RDS::DBInstance" | "AWS::RDS::DBCluster" => {
                property("Engine").and_then(database_engine)
            }
            "AWS::ElastiCache::CacheCluster" | "AWS::ElastiCache::ReplicationGroup" => {
                property("Engine").and_then(cache_engine)
            }
            "AWS::DynamoDB::Table" | "AWS::Serverless::SimpleTable" => Some("aws-dynamodb"),
            "AWS::S3::Bucket" => Some("aws-s3"),
            "AWS::SQS::Queue" => Some("aws-sqs"),
            "AWS::SNS::Topic" => Some("aws-sns"),
            _ => None,
        };
        let matched = match property("Engine").filter(|_| product.is_some()) {
            Some(engine) => format!("{matched} {engine}"),
            None => matched,
        };
        if let Some(found) = product.and_then(|p| {
            infrastructure_use(p, path, entry.lines(), "cloudformation.resource", &matched)
        }) {
            facts.uses.push(found);
        }
    }
}

/// A function: a service of definition `cloudformation` (built from its local `CodeUri`, with
/// the names of its environment variables) hosted on AWS Lambda.
fn function(
    path: &str,
    dir: &str,
    id: &str,
    ty: &str,
    entry: &Entry,
    global_env: &[Arc<str>],
    facts: &mut Facts,
) {
    let properties = entry.value.get("Properties");
    let serverless = ty == "AWS::Serverless::Function";
    let mut env_names: Vec<Arc<str>> = if serverless {
        global_env.to_vec()
    } else {
        Vec::new()
    };
    for name in properties.map(|p| variables(p)).unwrap_or_default() {
        push_unique(&mut env_names, name);
    }
    let code = if serverless {
        literal(properties.and_then(|p| p.get("CodeUri")))
    } else {
        None
    };
    let build_context = code
        .filter(|c| !c.contains("://"))
        .and_then(|c| join(dir, c))
        .map(Arc::from);
    let image = if serverless {
        literal(properties.and_then(|p| p.get("ImageUri")))
    } else {
        literal(
            properties
                .and_then(|p| p.get("Code"))
                .and_then(|c| c.get("ImageUri")),
        )
    }
    .map(Arc::from);
    let proof = evidence(
        path,
        entry.lines(),
        "cloudformation.function",
        &format!("Resources.{id} ({ty})"),
        Confidence::Exact,
    );
    facts.hosting.push(HostingFact {
        platform: Arc::from(LAMBDA),
        region: None,
        root: build_context.clone().unwrap_or_else(|| Arc::from(dir)),
        environment: None,
        evidence: proof.clone(),
    });
    facts.services.push(ServiceFact {
        definition: Arc::from("cloudformation"),
        file: Arc::from(path),
        variant: None,
        name: Arc::from(id),
        build_context,
        dockerfile: None,
        image,
        ports: Vec::new(),
        depends_on: Vec::new(),
        env_names,
        command: None,
        replicas: None,
        schedule: None,
        evidence: proof,
    });
}

/// The names of `Environment.Variables` (never their values).
fn variables(properties: &Node) -> Vec<Arc<str>> {
    let mut out: Vec<Arc<str>> = Vec::new();
    let entries = properties
        .get("Environment")
        .and_then(|e| e.get("Variables"))
        .map(|v| v.entries())
        .unwrap_or_default();
    for name in entries
        .iter()
        .filter_map(Entry::key_str)
        .map(str::trim)
        .filter(|n| is_env_name(n))
    {
        push_unique(&mut out, Arc::from(name));
    }
    out
}

/// A JSON value as a YAML node, each with the lines of its key path. An object with one key that
/// names an intrinsic function (`Ref`, `Fn::Sub`) is tagged with it, as `!Ref` and `!Sub` are in
/// YAML, so it is never read as a literal.
fn from_json(doc: &JsonDoc, value: &Json, path: &mut Vec<String>) -> Arc<Node> {
    let keys: Vec<&str> = path.iter().map(String::as_str).collect();
    let (first, last) = doc.lines_or_parent(&keys);
    let (value, tag) = match value {
        Json::Null => (
            Value::Scalar {
                text: String::new(),
                plain: true,
            },
            None,
        ),
        Json::Bool(b) => (
            Value::Scalar {
                text: b.to_string(),
                plain: true,
            },
            None,
        ),
        Json::Number(n) => (
            Value::Scalar {
                text: n.to_string(),
                plain: true,
            },
            None,
        ),
        Json::String(s) => (
            Value::Scalar {
                text: s.clone(),
                plain: false,
            },
            None,
        ),
        Json::Array(items) => {
            let mut nodes = Vec::new();
            for (i, item) in items.iter().enumerate() {
                path.push(i.to_string());
                nodes.push(from_json(doc, item, path));
                path.pop();
            }
            (Value::Seq(nodes), None)
        }
        Json::Object(map) => {
            let tag = match map.keys().collect::<Vec<_>>().as_slice() {
                [only] if *only == "Ref" || only.starts_with("Fn::") => {
                    Some(Arc::from(format!("!{only}")))
                }
                _ => None,
            };
            let mut entries = Vec::new();
            for (key, item) in map {
                path.push(key.clone());
                let keys: Vec<&str> = path.iter().map(String::as_str).collect();
                let (key_line, _) = doc.lines_or_parent(&keys);
                let value = from_json(doc, item, path);
                path.pop();
                entries.push(Entry {
                    key: Arc::new(Node {
                        value: Value::Scalar {
                            text: key.clone(),
                            plain: false,
                        },
                        first: key_line,
                        last: key_line,
                        tag: None,
                    }),
                    value,
                });
            }
            (Value::Map(entries), tag)
        }
    };
    Arc::new(Node {
        value,
        first,
        last,
        tag,
    })
}

#[cfg(test)]
#[path = "cloudformation_tests.rs"]
mod tests;
