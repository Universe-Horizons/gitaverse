//! The Terraform detector: the providers, resources, modules and backends of `*.tf` files.
//!
//! Well-known managed data stores, queues and buckets are uses of the catalogue's products;
//! compute services (ECS, Lambda, Cloud Run, App Service, ...) are hosting facts with the
//! provider's region. A folder's environments come from its path (`environments/<name>`,
//! `envs/<name>`) and from the `<name>.tfvars` files beside its `.tf` files, which are never
//! read: an environment found by a module call reaches the module's compute services.

use std::collections::BTreeMap;
use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, HostingFact};

use crate::common::{Input, evidence};
use crate::files::FileKind;
use crate::hcl::{self, Block};
use crate::paths::{dir_of, file_name, join};
use crate::products::{cache_engine, database_engine, infrastructure_use};

/// The detector's name.
pub(crate) const NAME: &str = "terraform";

/// How a resource type names its product.
#[derive(Clone, Copy)]
enum Names {
    /// Always this product.
    Product(&'static str),
    /// A relational engine in this attribute.
    Database(&'static str),
    /// A cache engine in this attribute.
    Cache(&'static str),
}

/// The resource types that declare a product of the catalogue.
const STORES: [(&str, Names); 17] = [
    ("aws_db_instance", Names::Database("engine")),
    ("aws_rds_cluster", Names::Database("engine")),
    ("aws_elasticache_cluster", Names::Cache("engine")),
    ("aws_elasticache_replication_group", Names::Cache("engine")),
    ("aws_sqs_queue", Names::Product("aws-sqs")),
    ("aws_sns_topic", Names::Product("aws-sns")),
    ("aws_s3_bucket", Names::Product("aws-s3")),
    ("aws_dynamodb_table", Names::Product("aws-dynamodb")),
    (
        "google_sql_database_instance",
        Names::Database("database_version"),
    ),
    (
        "google_storage_bucket",
        Names::Product("google-cloud-storage"),
    ),
    ("google_redis_instance", Names::Product("redis")),
    ("azurerm_postgresql_server", Names::Product("postgresql")),
    (
        "azurerm_postgresql_flexible_server",
        Names::Product("postgresql"),
    ),
    ("azurerm_mysql_flexible_server", Names::Product("mysql")),
    ("azurerm_mariadb_server", Names::Product("mariadb")),
    ("azurerm_redis_cache", Names::Product("redis")),
    (
        "azurerm_storage_account",
        Names::Product("azure-blob-storage"),
    ),
];

/// The resource types that run code, and the platform they run it on.
const COMPUTE: [(&str, &str); 17] = [
    ("aws_ecs_service", "AWS ECS"),
    ("aws_lambda_function", "AWS Lambda"),
    ("aws_apprunner_service", "AWS App Runner"),
    ("aws_elastic_beanstalk_environment", "AWS Elastic Beanstalk"),
    ("aws_eks_cluster", "AWS EKS"),
    ("google_cloud_run_service", "Google Cloud Run"),
    ("google_cloud_run_v2_service", "Google Cloud Run"),
    ("google_cloudfunctions_function", "Google Cloud Functions"),
    ("google_cloudfunctions2_function", "Google Cloud Functions"),
    ("google_container_cluster", "Google Kubernetes Engine"),
    ("google_app_engine_application", "Google App Engine"),
    ("azurerm_app_service", "Azure App Service"),
    ("azurerm_linux_web_app", "Azure App Service"),
    ("azurerm_windows_web_app", "Azure App Service"),
    ("azurerm_function_app", "Azure Functions"),
    ("azurerm_linux_function_app", "Azure Functions"),
    ("azurerm_container_app", "Azure Container Apps"),
];

/// The cloud of a provider or a backend, for an environment that names no compute service.
const CLOUDS: [(&str, &str); 6] = [
    ("aws", "AWS"),
    ("s3", "AWS"),
    ("google", "Google Cloud"),
    ("gcs", "Google Cloud"),
    ("azurerm", "Azure"),
    ("azure", "Azure"),
];

/// A place in a file: its path and lines.
#[derive(Clone)]
struct Place {
    path: Arc<str>,
    lines: (u32, u32),
}

/// What the `.tf` files of one folder declare.
#[derive(Default)]
struct Folder {
    /// `(name, region, place)`.
    providers: Vec<(String, Option<String>, Place)>,
    /// `(type, place)`.
    backends: Vec<(String, Place)>,
    /// `(name, local folder of its source, place)`.
    modules: Vec<(String, Option<String>, Place)>,
    /// The resource blocks, each with its file.
    resources: Vec<(Arc<str>, Block)>,
    /// The first block of the folder's first file.
    first: Option<Place>,
}

/// An environment of a folder: its name, and the values file that names it (none when the
/// folder's path does).
#[derive(Clone)]
struct Environment {
    name: String,
    values_file: Option<String>,
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    let mut folders: BTreeMap<&str, Folder> = BTreeMap::new();
    for file in input.files_of(&[FileKind::Terraform]) {
        let path: &str = &file.path;
        let folder = folders.entry(dir_of(path)).or_default();
        for block in hcl::scan(&file.text) {
            let place = Place {
                path: Arc::clone(&file.path),
                lines: (block.first, block.last),
            };
            if folder.first.is_none() {
                folder.first = Some(place.clone());
            }
            match block.kind.as_str() {
                "provider" => folder.providers.push((
                    block.label(0).to_owned(),
                    block.literal("region").map(str::to_owned),
                    place,
                )),
                "module" => {
                    let local = block
                        .literal("source")
                        .filter(|s| s.starts_with("./") || s.starts_with("../"))
                        .and_then(|s| join(dir_of(path), s));
                    folder
                        .modules
                        .push((block.label(0).to_owned(), local, place));
                }
                "terraform" => {
                    for backend in block.blocks.iter().filter(|b| b.kind == "backend") {
                        folder.backends.push((
                            backend.label(0).to_owned(),
                            Place {
                                path: Arc::clone(&file.path),
                                lines: (backend.first, backend.last),
                            },
                        ));
                    }
                }
                "resource" => folder.resources.push((Arc::clone(&file.path), block)),
                _ => {}
            }
        }
    }
    let environments: BTreeMap<&str, Vec<Environment>> = folders
        .keys()
        .map(|dir| (*dir, environments_of(input, dir)))
        .collect();
    for folder in folders.values() {
        for (path, block) in &folder.resources {
            if let Some(found) = store(path, block) {
                facts.uses.push(found);
            }
        }
    }
    let mut covered: Vec<(&str, String)> = Vec::new();
    for (dir, folder) in &folders {
        let callers: Vec<(&str, &str)> = folders
            .iter()
            .flat_map(|(caller, f)| {
                f.modules
                    .iter()
                    .filter(|(_, local, _)| local.as_deref() == Some(*dir))
                    .map(move |(name, _, _)| (*caller, name.as_str()))
            })
            .collect();
        for (path, block) in &folder.resources {
            let Some((_, platform)) = COMPUTE.iter().find(|(t, _)| *t == block.label(0)) else {
                continue;
            };
            let resource = format!("resource \"{}\" \"{}\"", block.label(0), block.label(1));
            let mut contexts: Vec<(Option<Environment>, Option<String>, String)> = Vec::new();
            if callers.is_empty() {
                let region = region_of(folder, block);
                push_contexts(&mut contexts, &environments, dir, region, &resource);
                covered.extend(environments_named(&environments, dir));
            } else {
                for (caller, module) in &callers {
                    let region = folders
                        .get(caller)
                        .and_then(|c| provider_region(c, block))
                        .or_else(|| region_of(folder, block));
                    let via = format!(
                        "{resource} via module \"{module}\" of {}",
                        if caller.is_empty() { "." } else { caller }
                    );
                    push_contexts(&mut contexts, &environments, caller, region, &via);
                    covered.extend(environments_named(&environments, caller));
                }
            }
            for (environment, region, matched) in contexts {
                facts.hosting.push(HostingFact {
                    platform: Arc::from(*platform),
                    region: region.map(Arc::from),
                    root: Arc::from(*dir),
                    environment: environment.map(|e| Arc::from(e.name)),
                    evidence: evidence(
                        path,
                        (block.first, block.last),
                        "terraform.compute",
                        &matched,
                        Confidence::Exact,
                    ),
                });
            }
        }
    }
    for (dir, folder) in &folders {
        for env in environments.get(dir).map(Vec::as_slice).unwrap_or_default() {
            if covered.contains(&(*dir, env.name.clone())) {
                continue;
            }
            if let Some(fact) = environment_fact(dir, folder, env) {
                facts.hosting.push(fact);
            }
        }
    }
}

/// A use of the product a resource declares, when it is one of the catalogue's.
fn store(path: &str, block: &Block) -> Option<gitaverse_arch_model::UseFact> {
    let (_, names) = STORES.iter().find(|(t, _)| *t == block.label(0))?;
    let (product, engine) = match names {
        Names::Product(id) => (Some(*id), None),
        Names::Database(attribute) => {
            let engine = block.literal(attribute)?;
            (database_engine(engine), Some(engine))
        }
        Names::Cache(attribute) => {
            let engine = block.literal(attribute)?;
            (cache_engine(engine), Some(engine))
        }
    };
    let matched = match engine {
        Some(engine) => format!(
            "resource \"{}\" \"{}\" ({engine})",
            block.label(0),
            block.label(1)
        ),
        None => format!("resource \"{}\" \"{}\"", block.label(0), block.label(1)),
    };
    infrastructure_use(
        product?,
        path,
        (block.first, block.last),
        "terraform.resource",
        &matched,
    )
}

/// The region of the provider a resource uses (the first block of its name with a literal
/// region), else the resource's own literal `region` or `location`.
fn region_of(folder: &Folder, block: &Block) -> Option<String> {
    provider_region(folder, block).or_else(|| {
        block
            .literal("region")
            .or_else(|| block.literal("location"))
            .map(str::to_owned)
    })
}

/// The literal region of the provider of a resource type (`aws` for `aws_ecs_service`;
/// `google-beta` too for a `google_` type) in `folder`.
fn provider_region(folder: &Folder, block: &Block) -> Option<String> {
    let prefix = block.label(0).split('_').next().unwrap_or("");
    folder
        .providers
        .iter()
        .filter(|(name, _, _)| name == prefix || name.strip_suffix("-beta") == Some(prefix))
        .find_map(|(_, region, _)| region.clone())
}

/// One context per environment of `dir` (one without an environment when it has none).
fn push_contexts(
    contexts: &mut Vec<(Option<Environment>, Option<String>, String)>,
    environments: &BTreeMap<&str, Vec<Environment>>,
    dir: &str,
    region: Option<String>,
    matched: &str,
) {
    let envs = environments.get(dir).map(Vec::as_slice).unwrap_or_default();
    if envs.is_empty() {
        contexts.push((None, region, matched.to_owned()));
        return;
    }
    for env in envs {
        let matched = match &env.values_file {
            Some(file) => format!("{matched} in {} ({file})", env.name),
            None => format!("{matched} in {}", env.name),
        };
        contexts.push((Some(env.clone()), region.clone(), matched));
    }
}

fn environments_named<'d>(
    environments: &BTreeMap<&'d str, Vec<Environment>>,
    dir: &'d str,
) -> Vec<(&'d str, String)> {
    environments
        .get(dir)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|e| (dir, e.name.clone()))
        .collect()
}

/// The environments of a folder: the `<name>` of an `environments/<name>` or `envs/<name>`
/// path, else one per `<name>.tfvars` or `<name>.tfvars.json` file in it (`terraform.tfvars` and
/// `*.auto.tfvars` name none), by name.
fn environments_of(input: &Input<'_>, dir: &str) -> Vec<Environment> {
    let segments: Vec<&str> = dir.split('/').collect();
    let from_path = segments
        .iter()
        .position(|s| *s == "environments" || *s == "envs")
        .and_then(|i| segments.get(i + 1))
        .filter(|s| !s.is_empty());
    if let Some(name) = from_path {
        return vec![Environment {
            name: (*name).to_owned(),
            values_file: None,
        }];
    }
    let mut out: Vec<Environment> = Vec::new();
    for path in &input.paths {
        if dir_of(path) != dir {
            continue;
        }
        let name = file_name(path);
        let Some(stem) = name
            .strip_suffix(".tfvars")
            .or_else(|| name.strip_suffix(".tfvars.json"))
        else {
            continue;
        };
        let auto = std::path::Path::new(stem)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("auto"));
        if stem.is_empty() || stem == "terraform" || auto {
            continue;
        }
        if !out.iter().any(|e| e.name == stem) {
            out.push(Environment {
                name: stem.to_owned(),
                values_file: Some((*path).to_owned()),
            });
        }
    }
    out
}

/// The fact for an environment no compute service carries: the folder's cloud (from its first
/// provider, else its backend) in that environment, citing the provider's or the backend's line
/// (else the folder's first block), with the path that names the environment in `matched`.
fn environment_fact(dir: &str, folder: &Folder, env: &Environment) -> Option<HostingFact> {
    let provider = folder.providers.first();
    let backend = folder.backends.first();
    let (cloud, region, place) = match (provider, backend) {
        (Some((name, region, place)), _) => (cloud_of(name), region.clone(), place),
        (None, Some((kind, place))) => (cloud_of(kind), None, place),
        (None, None) => ("Terraform", None, folder.first.as_ref()?),
    };
    let named_by = env
        .values_file
        .as_deref()
        .unwrap_or(if dir.is_empty() { "." } else { dir });
    Some(HostingFact {
        platform: Arc::from(cloud),
        region: region.map(Arc::from),
        root: Arc::from(dir),
        environment: Some(Arc::from(env.name.as_str())),
        evidence: evidence(
            &place.path,
            (place.lines.0, place.lines.0),
            "terraform.environment",
            &format!("environment \"{}\" ({named_by})", env.name),
            Confidence::Exact,
        ),
    })
}

fn cloud_of(name: &str) -> &'static str {
    let name = name.strip_suffix("-beta").unwrap_or(name);
    CLOUDS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("Terraform", |(_, cloud)| cloud)
}

#[cfg(test)]
#[path = "terraform_tests.rs"]
mod tests;
