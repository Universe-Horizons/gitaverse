//! Save and Export on real files (the OS file system adapter), trying to make them write where
//! they must not: a path with `..`, an absolute path, a `docs` folder that is a link to a folder
//! outside, a README that is a link, a `.gitaverse` folder that is a link, and a README with a
//! start marker and no end marker. Each is refused and nothing is written, inside the folder or
//! outside it; discovery and the preview write nothing at all.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-file tests: assertions, and the fixture is made with std::fs (the crate under \
              test still does no I/O)"
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitaverse_adapter_os::OsFileSystem;
use gitaverse_app_analysis::{InlinePool, RepoResolver};
use gitaverse_app_architecture::model::{ArchDocument, ArchModel};
use gitaverse_app_architecture::{
    ArchSettingsSource, ArchitectureDeps, ArchitectureService, ExportChoice, ExportRequest,
    Progress,
};
use gitaverse_arch_export::START_MARKER;
use gitaverse_change_map::LayerMap;
use gitaverse_domain::{RepoId, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{FileSystemPort, GitEngine};
use gitaverse_testing::{FakeClock, InMemoryDocumentStore};

struct NoRepos;

impl RepoResolver for NoRepos {
    fn resolve(&self, _id: &RepoId) -> Option<(RepositoryInfo, GitEngine)> {
        None
    }
}

/// The default analysis settings (flows are not used here).
struct DefaultAnalysis;

impl gitaverse_app_analysis::AnalysisSettingsSource for DefaultAnalysis {
    fn read(&self, _repo_path: &str) -> gitaverse_app_analysis::AnalysisSettings {
        gitaverse_app_analysis::AnalysisSettings::default()
    }
}

/// Fixed random bytes (flows are not used here).
struct ZeroRandom;

impl gitaverse_ports::SecureRandomPort for ZeroRandom {
    fn bytes(&self, length: usize) -> gitaverse_kernel::Result<Vec<u8>> {
        Ok(vec![0; length])
    }
}

struct NoLayers;

impl ArchSettingsSource for NoLayers {
    fn layers(&self, _root: &str) -> Option<LayerMap> {
        None
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn quiet(_: Progress) {}

/// Every file and link below `dir` with its bytes (a link as its target), links not followed.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(&path).unwrap();
                out.insert(path, target.to_string_lossy().as_bytes().to_vec());
            } else if meta.is_dir() {
                out.insert(path.clone(), Vec::new());
                stack.push(path);
            } else {
                out.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::os::unix::fs::symlink(target, at).unwrap();
}

struct Rig {
    /// Holds `repo` and `outside`.
    top: tempfile::TempDir,
    root: String,
    service: ArchitectureService,
    model: ArchModel,
}

impl Rig {
    fn repo(&self) -> PathBuf {
        self.top.path().join("repo")
    }

    fn outside(&self) -> PathBuf {
        self.top.path().join("outside")
    }

    fn all(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        snapshot(self.top.path())
    }

    fn export(&self, choice: Option<ExportChoice>) -> gitaverse_kernel::Result<Vec<String>> {
        let request = ExportRequest {
            choice,
            ..ExportRequest::default()
        };
        // The preview writes nothing, whatever it answers.
        let choice = request.choice.clone();
        let before = self.all();
        let preview =
            smol::block_on(
                self.service
                    .export_preview(&self.root, &self.model, &request, &o()),
            );
        assert_eq!(
            self.all(),
            before,
            "the preview of {choice:?} wrote nothing"
        );
        let written =
            smol::block_on(
                self.service
                    .export_write(&self.root, &self.model, &request, &o()),
            );
        assert_eq!(
            preview.is_ok(),
            written.is_ok(),
            "the preview and the write of {choice:?} agree"
        );
        written
    }
}

/// A small folder (`repo`, a package and a README) beside a folder outside it, and the model
/// discovered from it; discovery writes nothing.
fn rig() -> Rig {
    let top = tempfile::tempdir().unwrap();
    let repo = top.path().join("repo");
    std::fs::create_dir_all(repo.join("services/api")).unwrap();
    std::fs::create_dir_all(top.path().join("outside")).unwrap();
    std::fs::write(
        repo.join("package.json"),
        "{ \"name\": \"shop\", \"private\": true, \"workspaces\": [\"services/*\"] }\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("services/api/package.json"),
        "{ \"name\": \"api\", \"main\": \"index.js\", \"dependencies\": { \"express\": \"4.19.2\" } }\n",
    )
    .unwrap();
    std::fs::write(repo.join("README.md"), "# Shop\n\nA small shop.\n").unwrap();
    std::fs::write(top.path().join("outside/README.md"), "# Someone else's\n").unwrap();
    let service = ArchitectureService::new(ArchitectureDeps {
        fs: Arc::new(OsFileSystem::new()) as Arc<dyn FileSystemPort>,
        repos: Arc::new(NoRepos),
        settings: Arc::new(NoLayers),
        documents: Arc::new(InMemoryDocumentStore::new()),
        clock: Arc::new(FakeClock::new()),
        pool: Arc::new(InlinePool),
        gateway: None,
        analysis_settings: Arc::new(DefaultAnalysis),
        random: Arc::new(ZeroRandom),
    });
    let root = repo.to_string_lossy().into_owned();
    let before = snapshot(top.path());
    let discovered = smol::block_on(service.discover(&root, None, &quiet, &o())).unwrap();
    assert_eq!(snapshot(top.path()), before, "discovery wrote nothing");
    Rig {
        top,
        root,
        service,
        model: discovered.model,
    }
}

#[test]
fn a_custom_target_with_parent_segments_or_an_absolute_path_is_refused() {
    let r = rig();
    let before = r.all();
    let absolute = r.outside().join("architecture.md");
    for bad in [
        "../outside/architecture.md".to_owned(),
        "docs/../../outside/architecture.md".to_owned(),
        absolute.to_string_lossy().into_owned(),
        "docs/architecture.txt".to_owned(),
    ] {
        let e = r
            .export(Some(ExportChoice::Other(bad.clone())))
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad}");
    }
    assert_eq!(r.all(), before, "nothing was written");
}

#[cfg(unix)]
#[test]
fn a_docs_folder_that_links_outside_is_refused_and_nothing_is_written() {
    let r = rig();
    link(&r.outside(), &r.repo().join("docs"));
    let before = r.all();
    for choice in [
        ExportChoice::Docs,
        ExportChoice::Other("docs/system.md".to_owned()),
        ExportChoice::Other("docs/deeper/system.md".to_owned()),
    ] {
        let e = r.export(Some(choice.clone())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{choice:?}");
        assert_eq!(e.message().key, "architecture.outsideFolder", "{choice:?}");
    }
    assert_eq!(r.all(), before, "nothing was written, inside or outside");
}

#[cfg(unix)]
#[test]
fn a_readme_that_is_a_link_is_refused_and_nothing_is_written() {
    let r = rig();
    std::fs::remove_file(r.repo().join("README.md")).unwrap();
    link(&r.outside().join("README.md"), &r.repo().join("README.md"));
    let before = r.all();
    for choice in [None, Some(ExportChoice::Readme), Some(ExportChoice::Docs)] {
        let e = r.export(choice.clone()).unwrap_err();
        assert_eq!(e.message().key, "architecture.outsideFolder", "{choice:?}");
    }
    assert_eq!(
        r.all(),
        before,
        "nothing was written, the linked README included"
    );
}

#[test]
fn a_readme_with_a_start_marker_and_no_end_marker_is_refused() {
    let r = rig();
    std::fs::write(
        r.repo().join("README.md"),
        format!("# Shop\n\n{START_MARKER}\nmy own words\n"),
    )
    .unwrap();
    let before = r.all();
    for choice in [None, Some(ExportChoice::Readme), Some(ExportChoice::Docs)] {
        let e = r.export(choice.clone()).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{choice:?}");
    }
    assert_eq!(r.all(), before, "nothing was written");
}

#[cfg(unix)]
#[test]
fn a_gitaverse_folder_that_links_outside_is_never_written() {
    let r = rig();
    link(&r.outside(), &r.repo().join(".gitaverse"));
    let before = r.all();
    let document = ArchDocument::new(r.model.clone());
    let e = smol::block_on(r.service.write_saved(&r.root, &document, &o())).unwrap_err();
    assert_eq!(e.message().key, "architecture.outsideFolder");
    assert_eq!(r.all(), before, "nothing was written");
    // A saved file that is itself a link is refused too.
    std::fs::remove_file(r.repo().join(".gitaverse")).unwrap();
    std::fs::create_dir_all(r.repo().join(".gitaverse")).unwrap();
    link(
        &r.outside().join("README.md"),
        &r.repo().join(".gitaverse/architecture.json"),
    );
    let before = r.all();
    let e = smol::block_on(r.service.write_saved(&r.root, &document, &o())).unwrap_err();
    assert_eq!(e.message().key, "architecture.outsideFolder");
    assert_eq!(r.all(), before, "the linked file was not replaced");
}

#[cfg(unix)]
#[test]
fn an_excerpt_never_reads_through_a_link_or_out_of_the_folder() {
    let r = rig();
    link(&r.outside().join("README.md"), &r.repo().join("notes.md"));
    for bad in ["notes.md", "../outside/README.md"] {
        let e = smol::block_on(r.service.excerpt(&r.root, bad, 1, 1, &o())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad}");
    }
}

#[test]
fn the_docs_export_writes_only_the_document_and_the_readme() {
    let r = rig();
    let before = r.all();
    let written = r.export(Some(ExportChoice::Docs)).unwrap();
    assert_eq!(written, ["docs/architecture.md", "README.md"]);
    let after = r.all();
    let changed: Vec<PathBuf> = after
        .iter()
        .filter(|(p, bytes)| before.get(*p) != Some(*bytes))
        .map(|(p, _)| p.strip_prefix(r.repo()).unwrap().to_path_buf())
        .collect();
    assert_eq!(
        changed,
        [
            PathBuf::from("README.md"),
            PathBuf::from("docs"),
            PathBuf::from("docs/architecture.md")
        ]
    );
    // The README keeps its own text, and gains the link between the markers.
    let readme = std::fs::read_to_string(r.repo().join("README.md")).unwrap();
    assert!(readme.starts_with("# Shop\n\nA small shop.\n"), "{readme}");
}
