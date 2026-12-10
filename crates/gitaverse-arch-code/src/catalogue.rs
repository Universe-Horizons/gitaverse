//! The catalogue of known external systems (`catalogue.json`, embedded): each product with its
//! category, the relation a use makes, the label of that relation, and the names that reveal it
//! (package names per ecosystem, image names, hosts, configuration names, URL schemes and
//! programs).
//!
//! The file is read once into lookup tables. Package and image names are compared in lower
//! case; a host matcher is exact, or a suffix when it starts with a dot (`.stripe.com` matches
//! `stripe.com` and every subdomain of it); a configuration name matcher is exact, or a prefix
//! when it ends with `_`; an npm matcher that ends with `/` is a whole scope (`@sentry/`). When
//! several matchers fit, the longest wins.
//!
//! Dependencies are looked up in the form the manifest detectors write their names: a Python
//! distribution name (case folded, `_` and `.` read as `-`), a Go module path (a final `/v2`,
//! `/v76`… is dropped, so one matcher finds every major version), a Maven or Gradle
//! `group:artifact` and a `NuGet` package id (both in lower case).
//!
//! Imports are looked up by their dotted or slashed prefixes, the longest first: a Python module
//! against the import names of the pip matchers (`slack-sdk` is imported as `slack_sdk`) and the
//! `python` matchers for the names that differ (`MySQLdb` of `mysqlclient`); a Go import path
//! against the `go` matchers (`github.com/jackc/pgx/v5/pgxpool` continues `github.com/jackc/pgx`);
//! a Java or Kotlin import against the `java` package prefixes (a Maven group is often shared by
//! several products, so the packages are listed); a C# namespace against the `NuGet` ids (without
//! a final `.net`: `Stripe.net` gives `Stripe`) and the `dotnet` matchers for the namespaces that
//! differ (`Amazon.S3` of `AWSSDK.S3`).

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Ecosystem, ExternalCategory, RelationKind};
use serde::Deserialize;

use crate::Product;

/// The catalogue as written in `catalogue.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CatalogueFile {
    /// The products.
    pub(crate) products: Vec<Record>,
}

/// One product of the catalogue.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Record {
    /// The kebab-case id (`stripe`).
    pub(crate) id: Arc<str>,
    /// The product's name.
    pub(crate) name: Arc<str>,
    /// What it is.
    pub(crate) category: ExternalCategory,
    /// The relation a use of it makes.
    pub(crate) relation: RelationKind,
    /// The label of that relation (the protocol or the purpose: `SQL`, `HTTPS/JSON`).
    pub(crate) label: Arc<str>,
    /// The names that reveal it.
    pub(crate) matchers: Matchers,
}

/// The names that reveal a product.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Matchers {
    /// npm package names (a name ending with `/` is a whole scope).
    #[serde(default)]
    pub(crate) npm: Vec<String>,
    /// Cargo crate names.
    #[serde(default)]
    pub(crate) cargo: Vec<String>,
    /// Python distribution names.
    #[serde(default)]
    pub(crate) pip: Vec<String>,
    /// Python module names that are not a pip matcher's import name (`MySQLdb`,
    /// `google.cloud.storage`).
    #[serde(default)]
    pub(crate) python: Vec<String>,
    /// Go module paths, without a major-version suffix; also import path prefixes.
    #[serde(default)]
    pub(crate) go: Vec<String>,
    /// Maven coordinates (`group:artifact`).
    #[serde(default)]
    pub(crate) maven: Vec<String>,
    /// Java and Kotlin package prefixes (`com.stripe`).
    #[serde(default)]
    pub(crate) java: Vec<String>,
    /// `NuGet` package ids.
    #[serde(default)]
    pub(crate) nuget: Vec<String>,
    /// C# namespace prefixes that are not a `NuGet` id (`Amazon.S3`).
    #[serde(default)]
    pub(crate) dotnet: Vec<String>,
    /// Docker image names without registry or tag (`postgres`, `bitnami/redis`).
    #[serde(default)]
    pub(crate) images: Vec<String>,
    /// Hosts: exact, or a suffix with a leading dot.
    #[serde(default)]
    pub(crate) hosts: Vec<String>,
    /// Configuration names: exact, or a prefix ending with `_`.
    #[serde(default)]
    pub(crate) env: Vec<String>,
    /// URL schemes of connection strings (`postgres`).
    #[serde(default)]
    pub(crate) schemes: Vec<String>,
    /// Programs run as commands (`git`).
    #[serde(default)]
    pub(crate) commands: Vec<String>,
}

impl Matchers {
    /// Every matcher list with its name, for the catalogue lint.
    #[cfg(test)]
    pub(crate) fn lists(&self) -> [(&'static str, &[String]); 14] {
        [
            ("npm", &self.npm),
            ("cargo", &self.cargo),
            ("pip", &self.pip),
            ("python", &self.python),
            ("go", &self.go),
            ("maven", &self.maven),
            ("java", &self.java),
            ("nuget", &self.nuget),
            ("dotnet", &self.dotnet),
            ("images", &self.images),
            ("hosts", &self.hosts),
            ("env", &self.env),
            ("schemes", &self.schemes),
            ("commands", &self.commands),
        ]
    }
}

/// The catalogue with its lookup tables. Indexes point into `products`.
#[derive(Debug, Default)]
pub(crate) struct Catalogue {
    /// The products, in file order.
    pub(crate) products: Vec<Record>,
    npm: BTreeMap<String, usize>,
    npm_scopes: Vec<(String, usize)>,
    cargo: BTreeMap<String, usize>,
    rust_paths: BTreeMap<String, usize>,
    pip: BTreeMap<String, usize>,
    python: BTreeMap<String, usize>,
    go: BTreeMap<String, usize>,
    maven: BTreeMap<String, usize>,
    java: BTreeMap<String, usize>,
    nuget: BTreeMap<String, usize>,
    dotnet: BTreeMap<String, usize>,
    images: BTreeMap<String, usize>,
    hosts_exact: BTreeMap<String, usize>,
    hosts_suffix: Vec<(String, usize)>,
    env_exact: BTreeMap<String, usize>,
    env_prefix: Vec<(String, usize)>,
    schemes: BTreeMap<String, usize>,
    commands: BTreeMap<String, usize>,
    by_id: BTreeMap<Arc<str>, usize>,
}

/// The embedded catalogue file.
pub(crate) const CATALOGUE_JSON: &str = include_str!("catalogue.json");

/// The catalogue, read once. An unreadable file (a defect the catalogue tests catch) gives an
/// empty catalogue rather than a panic.
pub(crate) fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        serde_json::from_str::<CatalogueFile>(CATALOGUE_JSON)
            .map(|f| Catalogue::new(f.products))
            .unwrap_or_default()
    })
}

/// A Cargo crate name in the form Cargo compares (lower case, `_` as `-`).
pub(crate) fn cargo_key(name: &str) -> String {
    name.to_ascii_lowercase().replace('_', "-")
}

/// A Python distribution name in its normalised form (PEP 503).
pub(crate) fn pip_key(name: &str) -> String {
    name.to_ascii_lowercase().replace(['_', '.'], "-")
}

/// A Go module path without its major-version suffix (`/v5`), in lower case.
pub(crate) fn go_key(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    match lower.rsplit_once('/') {
        Some((head, last))
            if last.len() > 1
                && last.starts_with('v')
                && last.bytes().skip(1).all(|b| b.is_ascii_digit()) =>
        {
            head.to_owned()
        }
        _ => lower,
    }
}

/// The namespace a `NuGet` id names: the id in lower case without a final `.net`.
fn dotnet_key(id: &str) -> String {
    let lower = id.to_ascii_lowercase();
    lower
        .strip_suffix(".net")
        .map_or_else(|| lower.clone(), str::to_owned)
}

/// The longest prefix of `name` (cut at a `sep`) that `table` holds.
fn longest_prefix(table: &BTreeMap<String, usize>, name: &str, sep: char) -> Option<usize> {
    let mut key = name;
    loop {
        if let Some(&i) = table.get(key) {
            return Some(i);
        }
        key = key.rsplit_once(sep)?.0;
    }
}

impl Catalogue {
    /// Builds the lookup tables. A matcher listed twice keeps its first product (the lint test
    /// forbids it).
    pub(crate) fn new(products: Vec<Record>) -> Self {
        let mut c = Self::default();
        for (i, p) in products.iter().enumerate() {
            let m = &p.matchers;
            c.by_id.entry(p.id.clone()).or_insert(i);
            for n in &m.npm {
                let key = n.to_ascii_lowercase();
                if key.ends_with('/') {
                    c.npm_scopes.push((key, i));
                } else {
                    c.npm.entry(key).or_insert(i);
                }
            }
            for n in &m.cargo {
                c.cargo.entry(cargo_key(n)).or_insert(i);
                c.rust_paths
                    .entry(n.to_ascii_lowercase().replace('-', "_"))
                    .or_insert(i);
            }
            for n in &m.pip {
                c.pip.entry(pip_key(n)).or_insert(i);
            }
            for n in &m.python {
                c.python.entry(n.to_ascii_lowercase()).or_insert(i);
            }
            for n in &m.go {
                c.go.entry(go_key(n)).or_insert(i);
            }
            for n in &m.maven {
                c.maven.entry(n.to_ascii_lowercase()).or_insert(i);
            }
            for n in &m.java {
                c.java.entry(n.to_ascii_lowercase()).or_insert(i);
            }
            for n in &m.nuget {
                c.nuget.entry(n.to_ascii_lowercase()).or_insert(i);
            }
            for n in &m.dotnet {
                c.dotnet.entry(n.to_ascii_lowercase()).or_insert(i);
            }
            for n in &m.images {
                c.images.entry(n.to_ascii_lowercase()).or_insert(i);
            }
            for h in &m.hosts {
                let h = h.to_ascii_lowercase();
                if let Some(suffix) = h.strip_prefix('.') {
                    c.hosts_suffix.push((suffix.to_owned(), i));
                } else {
                    c.hosts_exact.entry(h).or_insert(i);
                }
            }
            for e in &m.env {
                if e.ends_with('_') {
                    c.env_prefix.push((e.clone(), i));
                } else {
                    c.env_exact.entry(e.clone()).or_insert(i);
                }
            }
            for s in &m.schemes {
                c.schemes.entry(s.to_ascii_lowercase()).or_insert(i);
            }
            for s in &m.commands {
                c.commands.entry(s.clone()).or_insert(i);
            }
        }
        // Import names derived from the package names, after the listed ones.
        for (i, p) in products.iter().enumerate() {
            for n in &p.matchers.pip {
                c.python.entry(pip_key(n).replace('-', "_")).or_insert(i);
            }
            for n in &p.matchers.nuget {
                c.dotnet.entry(dotnet_key(n)).or_insert(i);
            }
        }
        // Longest first, so the first fit is the longest.
        c.npm_scopes
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        c.hosts_suffix
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        c.env_prefix
            .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        c.products = products;
        c
    }

    /// The product at `index`.
    pub(crate) fn get(&self, index: usize) -> Option<&Record> {
        self.products.get(index)
    }

    /// The product with the id `id`.
    pub(crate) fn by_id(&self, id: &str) -> Option<&Record> {
        self.by_id.get(id).and_then(|&i| self.get(i))
    }

    /// The product of the npm package `name` (`@sendgrid/mail`).
    pub(crate) fn npm(&self, name: &str) -> Option<&Record> {
        let key = name.to_ascii_lowercase();
        let hit = self.npm.get(&key).copied().or_else(|| {
            self.npm_scopes
                .iter()
                .find(|(scope, _)| key.starts_with(scope.as_str()))
                .map(|(_, i)| *i)
        });
        hit.and_then(|i| self.get(i))
    }

    /// The product of a dependency of the ecosystem `eco`.
    pub(crate) fn dependency(&self, eco: Ecosystem, name: &str) -> Option<&Record> {
        let hit = match eco {
            Ecosystem::Npm => return self.npm(name),
            Ecosystem::Cargo => self.cargo.get(&cargo_key(name)),
            Ecosystem::Python => self.pip.get(&pip_key(name)),
            Ecosystem::Go => self.go.get(&go_key(name)),
            Ecosystem::Maven | Ecosystem::Gradle => self.maven.get(&name.to_ascii_lowercase()),
            Ecosystem::DotNet => self.nuget.get(&name.to_ascii_lowercase()),
            Ecosystem::Other => None,
        };
        hit.and_then(|&i| self.get(i))
    }

    /// The product of a Python module (`google.cloud.storage`, `stripe.checkout`), by its longest
    /// dotted prefix that the catalogue knows.
    pub(crate) fn python_module(&self, module: &str) -> Option<&Record> {
        longest_prefix(&self.python, &module.to_ascii_lowercase(), '.').and_then(|i| self.get(i))
    }

    /// The product of a Go import path (`github.com/jackc/pgx/v5/pgxpool`), by its longest
    /// prefix (cut at a `/`) that the catalogue knows.
    pub(crate) fn go_import(&self, path: &str) -> Option<&Record> {
        longest_prefix(&self.go, &path.to_ascii_lowercase(), '/').and_then(|i| self.get(i))
    }

    /// The product of a Java or Kotlin import (`com.stripe.model.Charge`), by its longest dotted
    /// prefix that the catalogue knows.
    pub(crate) fn java_import(&self, name: &str) -> Option<&Record> {
        longest_prefix(&self.java, &name.to_ascii_lowercase(), '.').and_then(|i| self.get(i))
    }

    /// The product of a C# namespace (`SendGrid.Helpers.Mail`), by its longest dotted prefix
    /// that the catalogue knows.
    pub(crate) fn dotnet_namespace(&self, namespace: &str) -> Option<&Record> {
        longest_prefix(&self.dotnet, &namespace.to_ascii_lowercase(), '.').and_then(|i| self.get(i))
    }

    /// The product whose crate a Rust path starts with (`keyring` in `keyring::Entry`).
    pub(crate) fn rust_path(&self, first_segment: &str) -> Option<&Record> {
        self.rust_paths
            .get(first_segment)
            .and_then(|&i| self.get(i))
    }

    /// The product of an image name without registry and tag, tried whole and then by its last
    /// segment (`bitnami/redis`, then `redis`).
    pub(crate) fn image(&self, repository: &str) -> Option<&Record> {
        let key = repository.to_ascii_lowercase();
        let hit = self.images.get(&key).copied().or_else(|| {
            key.rsplit('/')
                .next()
                .and_then(|last| self.images.get(last).copied())
        });
        hit.and_then(|i| self.get(i))
    }

    /// The product of a host name (lower case, without port).
    pub(crate) fn host(&self, host: &str) -> Option<&Record> {
        // An exact matcher is as long as the host, so it beats every suffix.
        let hit = self.hosts_exact.get(host).copied().or_else(|| {
            self.hosts_suffix
                .iter()
                .find(|(s, _)| {
                    host == s
                        || host
                            .strip_suffix(s.as_str())
                            .is_some_and(|head| head.ends_with('.'))
                })
                .map(|(_, i)| *i)
        });
        hit.and_then(|i| self.get(i))
    }

    /// The product a configuration name suggests.
    pub(crate) fn env(&self, name: &str) -> Option<&Record> {
        let hit = self.env_exact.get(name).copied().or_else(|| {
            self.env_prefix
                .iter()
                .find(|(p, _)| name.starts_with(p.as_str()) && name.len() > p.len())
                .map(|(_, i)| *i)
        });
        hit.and_then(|i| self.get(i))
    }

    /// The product of a connection-string scheme (`postgres`).
    pub(crate) fn scheme(&self, scheme: &str) -> Option<&Record> {
        self.schemes
            .get(&scheme.to_ascii_lowercase())
            .and_then(|&i| self.get(i))
    }

    /// The product of a program run as a command (`git`).
    pub(crate) fn command(&self, program: &str) -> Option<&Record> {
        self.commands.get(program).and_then(|&i| self.get(i))
    }
}

impl Record {
    /// The public view of this record.
    pub(crate) fn product(&self) -> Product {
        Product {
            id: self.id.clone(),
            name: self.name.clone(),
            category: self.category,
        }
    }
}

#[cfg(test)]
mod tests;
