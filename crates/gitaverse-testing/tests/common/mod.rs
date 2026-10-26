//! Real repositories for the integration tests, built with `gitaverse-git-fixtures` (as the
//! TypeScript integration tests use `@gitaverse/git-fixtures`): `RepoFixture`, the scenario
//! catalogue and `Repo::snapshot()`. This module only adds the glue of
//! `in-memory-read-model.int.test.ts`: `contents_of` and `scenario_of` (snapshot plus contents,
//! converted with `scenario_from_snapshot`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

use std::collections::{BTreeMap, HashMap};

use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, RepoFixture, RepoFixtureBuilder, ScenarioName};
use gitaverse_testing::read_model::{
    FixtureSnapshot, FromSnapshotOptions, ScenarioData, SnapshotLocation, blob_key,
    scenario_from_snapshot,
};

/// A repository with the isolated environment it lives in. Fields drop in declaration order,
/// so the repository directory goes before the environment.
pub struct Fixture {
    pub repo: Repo,
    pub env: IsolatedGitEnv,
}

impl std::ops::Deref for Fixture {
    type Target = Repo;

    fn deref(&self) -> &Repo {
        &self.repo
    }
}

impl Fixture {
    /// Builds `recipe` on a fresh `RepoFixture` in a new isolated environment.
    pub fn build(recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Self {
        let env = IsolatedGitEnv::new();
        let repo = recipe(RepoFixture::in_env(&env)).build().unwrap();
        Self { repo, env }
    }

    /// The scenario `name` of the git-fixtures catalogue.
    pub fn scenario(name: ScenarioName) -> Self {
        let env = IsolatedGitEnv::new();
        let repo = name.build(&env).unwrap();
        Self { repo, env }
    }

    /// `git` in the repository; panics on failure.
    pub fn git(&self, args: &[&str]) -> Vec<u8> {
        self.repo.git(args).unwrap().stdout
    }

    /// Trimmed text of `git` in the repository.
    pub fn git_text(&self, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.git(args)).trim().to_owned()
    }

    /// Where the repository lives.
    pub fn location(&self) -> SnapshotLocation {
        let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
        SnapshotLocation {
            path: text(self.repo.path()),
            git_dir: text(self.repo.git_dir()),
            common_dir: text(self.repo.common_dir()),
        }
    }

    /// `RepoFixture.snapshot()` as the structural `FixtureSnapshot` of the read model (the TS
    /// type is declared structurally in `packages/testing`, which may not import git-fixtures;
    /// both serialise to the same camelCase JSON).
    pub fn snapshot(&self) -> FixtureSnapshot {
        let snapshot = self.repo.snapshot().unwrap();
        serde_json::from_value(serde_json::to_value(&snapshot).unwrap()).unwrap()
    }

    /// File contents and non-default modes of every commit, read with real git (the
    /// `contentsOf` helper of the TypeScript integration test).
    pub fn contents_of(
        &self,
        oids: &[String],
    ) -> (BTreeMap<String, Vec<u8>>, BTreeMap<String, String>) {
        let mut blobs = BTreeMap::new();
        let mut modes = BTreeMap::new();
        let mut cache: HashMap<String, Vec<u8>> = HashMap::new();
        for oid in oids {
            let listing = self.git(&["ls-tree", "-r", "-z", oid]);
            for rec in listing.split(|b| *b == 0).filter(|r| !r.is_empty()) {
                let tab = rec.iter().position(|b| *b == b'\t').unwrap();
                let meta = String::from_utf8_lossy(&rec[..tab]).into_owned();
                let path = String::from_utf8(rec[tab + 1..].to_vec()).unwrap();
                let parts: Vec<&str> = meta.split(' ').collect();
                let (mode, kind, id) = (parts[0], parts[1], parts[2]);
                let key = blob_key(oid, &path);
                if kind == "blob" {
                    let bytes = cache
                        .entry(id.to_owned())
                        .or_insert_with(|| self.git(&["cat-file", "blob", id]))
                        .clone();
                    blobs.insert(key.clone(), bytes);
                } else {
                    // A gitlink: the fake models it as a file whose mode is 160000.
                    blobs.insert(key.clone(), Vec::new());
                }
                if mode != "100644" {
                    modes.insert(key, mode.to_owned());
                }
            }
        }
        (blobs, modes)
    }

    /// `ScenarioData` of the repository: snapshot plus contents read from git (TS `scenarioOf`).
    pub fn scenario_data(&self) -> ScenarioData {
        let snapshot = self.snapshot();
        let oids: Vec<String> = snapshot.commits.iter().map(|c| c.oid.clone()).collect();
        let (blobs, modes) = self.contents_of(&oids);
        let mut data = scenario_from_snapshot(
            &snapshot,
            &self.location(),
            FromSnapshotOptions {
                blobs,
                ..FromSnapshotOptions::default()
            },
        );
        data.modes = modes;
        data
    }
}

/// Lossy text of `bytes`.
pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
