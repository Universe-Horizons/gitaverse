//! Layers: which architectural layer a changed path belongs to (UI, Core, Adapters, ...), the
//! split of the composition bar above the changed-files tree.
//!
//! A [`LayerMap`] is an ordered list of rules; the first rule with a matching pattern wins and a
//! path no rule matches is in [`LayerMap::OTHER`]. The built-in rules map every crate of the
//! Gitaverse workspace; a repository configures its own through the `ui.diffLayers` setting.

use std::sync::Arc;

use crate::glob::{Glob, GlobError, split_path};
use crate::sha256::sha256;

/// One layer and the patterns of its paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerRule {
    /// The layer's name, as the legend shows it.
    pub layer: Arc<str>,
    /// Its paths.
    pub patterns: Vec<Glob>,
}

/// The layers of a repository, in legend order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerMap {
    rules: Vec<LayerRule>,
}

/// The built-in rules: `(layer, patterns)`, first match wins.
const DEFAULT_RULES: &[(&str, &[&str])] = &[
    ("UI", &["crates/*-ui-*/**"]),
    (
        "API + ports",
        &["crates/*-api/**", "crates/*-api-*/**", "crates/*-ports/**"],
    ),
    (
        "Core",
        &[
            "crates/*-app-*/**",
            "crates/*-application/**",
            "crates/*-{kernel,domain,graph,patch,change-map,code-evidence}/**",
            "crates/*-arch-*/**",
        ],
    ),
    (
        "Adapters",
        &[
            "crates/*-adapter-*/**",
            "crates/*-git-{engine,exec,read,write,remote,rewrite,blame,parsers}/**",
            "crates/*-hosting-common/**",
        ],
    ),
    (
        "Tooling",
        &[
            "crates/*-{xtask,testing,test-support,application-testing,git-fixtures,desktop,host,cli}/**",
            "crates/*-imagination-mcp/**",
            ".github/**",
            "xtask/**",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain*",
            "clippy.toml",
            "rustfmt.toml",
            "deny.toml",
            ".cargo/**",
            ".gitignore",
            ".gitattributes",
            ".editorconfig",
        ],
    ),
    ("Docs", &["docs/**", "**/*.md"]),
];

impl LayerMap {
    /// The layer of a path no rule matches.
    pub const OTHER: &'static str = "Other";

    /// The built-in rules (every crate of the Gitaverse workspace, its tooling and docs).
    pub fn default_rules() -> Self {
        let rules = DEFAULT_RULES
            .iter()
            .map(|(layer, patterns)| LayerRule {
                layer: Arc::from(*layer),
                patterns: patterns.iter().filter_map(|p| Glob::new(p).ok()).collect(),
            })
            .collect();
        Self { rules }
    }

    /// The layers of a `ui.diffLayers` value: `(name, patterns)` in order. An empty list means
    /// the built-in rules.
    ///
    /// # Errors
    ///
    /// The first pattern that does not compile.
    pub fn from_spec(spec: &[(String, Vec<String>)]) -> Result<Self, GlobError> {
        if spec.is_empty() {
            return Ok(Self::default_rules());
        }
        let rules = spec
            .iter()
            .map(|(layer, patterns)| {
                Ok(LayerRule {
                    layer: Arc::from(layer.as_str()),
                    patterns: patterns
                        .iter()
                        .map(|p| Glob::new(p))
                        .collect::<Result<_, _>>()?,
                })
            })
            .collect::<Result<_, GlobError>>()?;
        Ok(Self { rules })
    }

    /// The rules, in order.
    pub fn rules(&self) -> &[LayerRule] {
        &self.rules
    }

    /// The layer of `path`: the first rule with a matching pattern, else [`Self::OTHER`].
    pub fn layer_of(&self, path: &str) -> &str {
        let segments = split_path(path);
        self.rules
            .iter()
            .find(|r| r.patterns.iter().any(|g| g.matches_segments(&segments)))
            .map_or(Self::OTHER, |r| &r.layer)
    }

    /// The legend order: the rules' layers (each once), then [`Self::OTHER`].
    pub fn order(&self) -> impl Iterator<Item = &str> {
        let mut seen: Vec<&str> = Vec::with_capacity(self.rules.len() + 1);
        for r in &self.rules {
            if !seen.contains(&&*r.layer) {
                seen.push(&r.layer);
            }
        }
        if !seen.contains(&Self::OTHER) {
            seen.push(Self::OTHER);
        }
        seen.into_iter()
    }

    /// The position of `layer` in [`Self::order`] (unknown layers sort last).
    pub fn rank(&self, layer: &str) -> usize {
        self.order().position(|l| l == layer).unwrap_or(usize::MAX)
    }

    /// SHA-256 of the canonical rules (`layer\0pattern\0…\n` per rule): what an analysis
    /// cached for one layer map must not be reused under another.
    pub fn fingerprint(&self) -> [u8; 32] {
        let mut canon = String::new();
        for r in &self.rules {
            canon.push_str(&r.layer);
            for p in &r.patterns {
                canon.push('\0');
                canon.push_str(p.as_str());
            }
            canon.push('\n');
        }
        sha256(canon.as_bytes())
    }
}

impl Default for LayerMap {
    fn default() -> Self {
        Self::default_rules()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Every crate directory of the workspace (keep in step with `crates/`; the next test
    /// fails when a crate is added without a row here).
    const WORKSPACE_CRATES: &[(&str, &str)] = &[
        ("gitaverse-adapter-credentials", "Adapters"),
        ("gitaverse-adapter-git-bundled", "Adapters"),
        ("gitaverse-adapter-gpg", "Adapters"),
        ("gitaverse-adapter-hosting-azure", "Adapters"),
        ("gitaverse-adapter-hosting-bitbucket-cloud", "Adapters"),
        ("gitaverse-adapter-hosting-bitbucket-dc", "Adapters"),
        ("gitaverse-adapter-hosting-gitea", "Adapters"),
        ("gitaverse-adapter-claude", "Adapters"),
        ("gitaverse-adapter-keyring", "Adapters"),
        ("gitaverse-adapter-hosting-github", "Adapters"),
        ("gitaverse-adapter-hosting-gitlab", "Adapters"),
        ("gitaverse-adapter-os", "Adapters"),
        ("gitaverse-adapter-pty", "Adapters"),
        ("gitaverse-api", "API + ports"),
        ("gitaverse-api-hosting", "API + ports"),
        ("gitaverse-api-local", "API + ports"),
        ("gitaverse-api-productivity", "API + ports"),
        ("gitaverse-api-analysis", "API + ports"),
        ("gitaverse-api-architecture", "API + ports"),
        ("gitaverse-api-remote", "API + ports"),
        ("gitaverse-api-rewrite", "API + ports"),
        ("gitaverse-app-appstate", "Core"),
        ("gitaverse-app-commands", "Core"),
        ("gitaverse-app-files", "Core"),
        ("gitaverse-app-integrations", "Core"),
        ("gitaverse-app-local", "Core"),
        ("gitaverse-app-maintenance", "Core"),
        ("gitaverse-app-queries", "Core"),
        ("gitaverse-app-remote", "Core"),
        ("gitaverse-app-rewrite", "Core"),
        ("gitaverse-app-search", "Core"),
        ("gitaverse-app-session", "Core"),
        ("gitaverse-app-settings", "Core"),
        ("gitaverse-app-signing", "Core"),
        ("gitaverse-app-terminal", "Core"),
        ("gitaverse-app-workspaces", "Core"),
        ("gitaverse-arch-code", "Core"),
        ("gitaverse-arch-detect", "Core"),
        ("gitaverse-arch-export", "Core"),
        ("gitaverse-arch-manifests", "Core"),
        ("gitaverse-arch-model", "Core"),
        ("gitaverse-app-analysis", "Core"),
        ("gitaverse-app-architecture", "Core"),
        ("gitaverse-application", "Core"),
        ("gitaverse-application-testing", "Tooling"),
        ("gitaverse-change-map", "Core"),
        ("gitaverse-code-evidence", "Core"),
        ("gitaverse-cli", "Tooling"),
        ("gitaverse-desktop", "Tooling"),
        ("gitaverse-domain", "Core"),
        ("gitaverse-git-blame", "Adapters"),
        ("gitaverse-git-engine", "Adapters"),
        ("gitaverse-git-exec", "Adapters"),
        ("gitaverse-git-fixtures", "Tooling"),
        ("gitaverse-git-parsers", "Adapters"),
        ("gitaverse-git-read", "Adapters"),
        ("gitaverse-git-remote", "Adapters"),
        ("gitaverse-git-rewrite", "Adapters"),
        ("gitaverse-git-write", "Adapters"),
        ("gitaverse-graph", "Core"),
        ("gitaverse-host", "Tooling"),
        ("gitaverse-hosting-common", "Adapters"),
        ("gitaverse-imagination-mcp", "Tooling"),
        ("gitaverse-kernel", "Core"),
        ("gitaverse-patch", "Core"),
        ("gitaverse-ports", "API + ports"),
        ("gitaverse-test-support", "Tooling"),
        ("gitaverse-testing", "Tooling"),
        ("gitaverse-ui-diff", "UI"),
        ("gitaverse-ui-graph", "UI"),
        ("gitaverse-ui-imagination", "UI"),
        ("gitaverse-ui-architecture", "UI"),
        ("gitaverse-ui-macos-pen", "UI"),
        ("gitaverse-ui-model", "UI"),
        ("gitaverse-ui-overlays", "UI"),
        ("gitaverse-ui-panels", "UI"),
        ("gitaverse-ui-repo", "UI"),
        ("gitaverse-ui-theme", "UI"),
        ("gitaverse-xtask", "Tooling"),
    ];

    /// The checked-in list of the workspace's crate directories (one per line).
    const CRATE_LIST: &str = include_str!("../tests/workspace-crates.txt");

    #[test]
    fn the_default_rules_map_every_workspace_crate_to_its_layer() {
        let map = LayerMap::default_rules();
        for (name, layer) in WORKSPACE_CRATES {
            for file in ["src/lib.rs", "Cargo.toml", "tests/x.rs", "PARITY.md"] {
                let path = format!("crates/{name}/{file}");
                assert_eq!(map.layer_of(&path), *layer, "{path}");
            }
        }
    }

    /// Fails when `crates/` gains a directory without a row above: update
    /// `tests/workspace-crates.txt` (`ls crates > crates/gitaverse-change-map/tests/workspace-crates.txt`)
    /// and the table.
    #[test]
    fn the_crate_table_covers_the_checked_in_crate_list() {
        let mut listed: Vec<&str> = CRATE_LIST.lines().filter(|l| !l.is_empty()).collect();
        let mut table: Vec<&str> = WORKSPACE_CRATES.iter().map(|(n, _)| *n).collect();
        listed.sort_unstable();
        table.sort_unstable();
        assert_eq!(
            listed, table,
            "update WORKSPACE_CRATES and workspace-crates.txt"
        );
    }

    /// The pattern of the pure architecture crates (`crates/*-arch-*/**`) is in the Core rule,
    /// so the application, API and view crates of the feature keep the layers of their names.
    #[test]
    fn the_architecture_crates_of_every_layer_keep_their_layers() {
        let map = LayerMap::default_rules();
        for (name, layer) in [
            ("gitaverse-arch-model", "Core"),
            ("gitaverse-app-architecture", "Core"),
            ("gitaverse-api-architecture", "API + ports"),
            ("gitaverse-ui-architecture", "UI"),
        ] {
            assert_eq!(
                map.layer_of(&format!("crates/{name}/src/lib.rs")),
                layer,
                "{name}"
            );
        }
    }

    #[test]
    fn root_files_tooling_and_docs_have_their_layers() {
        let map = LayerMap::default_rules();
        for (path, layer) in [
            ("Cargo.toml", "Tooling"),
            ("Cargo.lock", "Tooling"),
            ("rust-toolchain.toml", "Tooling"),
            ("clippy.toml", "Tooling"),
            ("rustfmt.toml", "Tooling"),
            (".cargo/config.toml", "Tooling"),
            (".cargo/mutants.toml", "Tooling"),
            (".github/CODEOWNERS", "Tooling"),
            (".gitignore", "Tooling"),
            (".gitattributes", "Tooling"),
            (".editorconfig", "Tooling"),
            ("CHANGELOG.md", "Docs"),
            ("README.md", "Docs"),
            ("docs/documentation/testing.md", "Docs"),
            ("docs/management/decisions/0001.md", "Docs"),
        ] {
            assert_eq!(map.layer_of(path), layer, "{path}");
            assert_ne!(map.layer_of(path), LayerMap::OTHER);
        }
        assert_eq!(map.layer_of("somewhere/else.txt"), LayerMap::OTHER);
    }

    #[test]
    fn the_legend_order_ends_with_other() {
        let map = LayerMap::default_rules();
        let order: Vec<&str> = map.order().collect();
        assert_eq!(
            order,
            [
                "UI",
                "API + ports",
                "Core",
                "Adapters",
                "Tooling",
                "Docs",
                "Other"
            ]
        );
        assert_eq!(map.rank("Core"), 2);
        assert_eq!(map.rank("nope"), usize::MAX);
    }

    #[test]
    fn a_spec_replaces_the_rules_and_an_empty_one_keeps_them() {
        let spec = vec![
            ("Web".to_owned(), vec!["web/**".to_owned()]),
            ("Server".to_owned(), vec!["server/**".to_owned()]),
        ];
        let map = LayerMap::from_spec(&spec).unwrap();
        assert_eq!(map.layer_of("web/app.ts"), "Web");
        assert_eq!(map.layer_of("server/main.go"), "Server");
        assert_eq!(map.layer_of("crates/gitaverse-ui-model/x.rs"), "Other");
        assert_eq!(map.rules().len(), 2);
        assert_eq!(LayerMap::from_spec(&[]).unwrap(), LayerMap::default());
        let bad = vec![("X".to_owned(), vec!["{a".to_owned()])];
        assert_eq!(LayerMap::from_spec(&bad), Err(GlobError::UnbalancedBraces));
    }

    #[test]
    fn the_fingerprint_follows_the_rules() {
        let a = LayerMap::default_rules();
        assert_eq!(a.fingerprint(), LayerMap::default_rules().fingerprint());
        let b = LayerMap::from_spec(&[("UI".to_owned(), vec!["ui/**".to_owned()])]).unwrap();
        assert_ne!(a.fingerprint(), b.fingerprint());
    }

    proptest! {
        #[test]
        fn layer_of_is_total_and_deterministic(path in "[a-z.*?{}/_-]{0,40}") {
            let map = LayerMap::default_rules();
            let layer = map.layer_of(&path).to_owned();
            prop_assert_eq!(map.layer_of(&path), layer.as_str());
            prop_assert!(map.order().any(|l| l == layer));
        }
    }
}
