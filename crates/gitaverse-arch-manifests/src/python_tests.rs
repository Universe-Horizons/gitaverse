use gitaverse_arch_model::{SourceFile, TreeEntry};

use super::*;

fn run(files: &[(&str, &str)], tree: &[&str]) -> Facts {
    let files: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile {
            path: Arc::from(*path),
            role: gitaverse_arch_model::FileRole::Manifest,
            text: Arc::from(*text),
        })
        .collect();
    let tree: Vec<TreeEntry> = tree
        .iter()
        .map(|p| TreeEntry {
            path: Arc::from(*p),
            size: None,
        })
        .collect();
    let input = Input::new(&tree, &files);
    let mut facts = Facts::default();
    detect(&input, &mut facts);
    facts
}

fn deps(facts: &Facts) -> Vec<(String, DepKind)> {
    facts
        .packages
        .iter()
        .flat_map(|p| &p.deps)
        .map(|d| (d.name.to_string(), d.kind))
        .collect()
}

#[test]
fn pep508_names_lose_extras_versions_markers_and_urls() {
    for (text, name) in [
        ("Django>=4.2", Some("Django")),
        ("psycopg2-binary==2.9.9", Some("psycopg2-binary")),
        ("uvicorn[standard] >=0.29", Some("uvicorn")),
        ("requests; python_version < \"3.8\"", Some("requests")),
        ("pkg @ https://example.invalid/pkg.whl", Some("pkg")),
        ("zope.interface~=6.0", Some("zope.interface")),
        ("  typing_extensions", Some("typing_extensions")),
        ("foo (>=1.0)", Some("foo")),
        ("./libs/core", None),
        ("git+https://example.invalid/x.git", None),
        ("https://example.invalid/x.whl", None),
        ("-r base.txt", None),
        ("", None),
    ] {
        assert_eq!(requirement_name(text), name, "{text}");
    }
    assert_eq!(normalise("Zope_Interface.x"), "zope-interface-x");
}

#[test]
fn requirement_files_name_what_they_hold() {
    let facts = run(
        &[
            (
                "requirements.txt",
                "# runtime\nDjango>=4.2  # web\n-r base.txt\npsycopg2-binary==2.9 \\\n    --hash=sha256:00\ncelery[redis]\n--index-url https://example.invalid/simple\n",
            ),
            ("requirements-dev.txt", "pytest\nblack\n"),
        ],
        &["manage.py"],
    );
    assert_eq!(
        deps(&facts),
        [
            ("Django".to_owned(), DepKind::Normal),
            ("psycopg2-binary".to_owned(), DepKind::Normal),
            ("celery".to_owned(), DepKind::Normal),
            ("pytest".to_owned(), DepKind::Dev),
            ("black".to_owned(), DepKind::Dev),
        ]
    );
    let package = &facts.packages[0];
    assert_eq!(&*package.name, "app");
    assert_eq!(package.evidence.confidence, Confidence::Guess);
    assert_eq!(&*package.manifest, "requirements.txt");
    let psycopg = &package.deps[1];
    assert_eq!(
        psycopg.evidence.lines.map(|l| (l.start, l.lines)),
        Some((4, 2))
    );
    // Django and Celery: a web app and a worker, Django confirmed by manage.py.
    let kinds: Vec<(&str, ContainerKind, Confidence)> = facts
        .deployables
        .iter()
        .map(|d| (&*d.name, d.kind, d.kind_confidence))
        .collect();
    assert_eq!(
        kinds,
        [
            ("web", ContainerKind::WebApp, Confidence::Heuristic),
            ("worker", ContainerKind::Worker, Confidence::Heuristic)
        ]
    );
    assert_eq!(
        &*facts.deployables[0].evidence.matched,
        "dependency Django (manage.py)"
    );
}

#[test]
fn django_without_manage_py_is_a_guess() {
    let facts = run(
        &[(
            "site/pyproject.toml",
            "[project]\nname = \"site\"\ndependencies = [\"django\"]\n",
        )],
        &[],
    );
    assert_eq!(facts.deployables[0].kind, ContainerKind::WebApp);
    assert_eq!(facts.deployables[0].kind_confidence, Confidence::Guess);
    assert_eq!(&*facts.deployables[0].name, "site");
}

#[test]
fn pyproject_groups_extras_and_build_requirements_have_their_kinds() {
    let text = r#"[build-system]
requires = ["hatchling"]

[project]
name = "svc"
dependencies = ["fastapi>=0.110", "stripe"]

[project.optional-dependencies]
postgres = ["asyncpg"]
test = ["pytest"]

[project.scripts]
svc = "svc.cli:main"

[dependency-groups]
lint = ["ruff"]
"#;
    let facts = run(&[("pyproject.toml", text)], &[]);
    assert_eq!(
        deps(&facts),
        [
            ("hatchling".to_owned(), DepKind::Build),
            ("fastapi".to_owned(), DepKind::Normal),
            ("stripe".to_owned(), DepKind::Normal),
            ("asyncpg".to_owned(), DepKind::Normal),
            ("pytest".to_owned(), DepKind::Dev),
            ("ruff".to_owned(), DepKind::Dev),
        ]
    );
    assert_eq!(facts.deployables.len(), 1, "the API, not its script");
    assert_eq!(facts.deployables[0].kind, ContainerKind::Api);
}

#[test]
fn poetry_groups_other_than_main_are_dev() {
    let text = r#"[tool.poetry]
name = "jobs"

[tool.poetry.dependencies]
python = "^3.12"
rq = "^1.16"
shared = { path = "../shared", develop = true }

[tool.poetry.group.main.dependencies]
boto3 = "*"

[tool.poetry.group.test.dependencies]
pytest = "*"

[tool.poetry.dev-dependencies]
mypy = "*"
"#;
    let facts = run(
        &[
            ("jobs/pyproject.toml", text),
            ("shared/setup.cfg", "[metadata]\nname = shared-lib\n"),
        ],
        &[],
    );
    let jobs = facts.packages.iter().find(|p| &*p.name == "jobs").unwrap();
    let got: Vec<(&str, DepKind, Option<&str>)> = jobs
        .deps
        .iter()
        .map(|d| (&*d.name, d.kind, d.member_root.as_deref()))
        .collect();
    assert_eq!(
        got,
        [
            ("rq", DepKind::Normal, None),
            ("shared", DepKind::Normal, Some("shared")),
            ("boto3", DepKind::Normal, None),
            ("pytest", DepKind::Dev, None),
            ("mypy", DepKind::Dev, None),
        ]
    );
    assert_eq!(facts.deployables[0].kind, ContainerKind::Worker);
    assert_eq!(&*facts.deployables[0].name, "jobs");
}

#[test]
fn setup_py_and_setup_cfg_are_read_by_a_tolerant_scan() {
    let setup_py = r#"from setuptools import setup

setup(
    name="toolkit",
    install_requires=[
        "click>=8",
        'requests',
    ],
    tests_require=["pytest"],
    entry_points={
        "console_scripts": ["tk = toolkit.cli:main"],
    },
)
"#;
    let facts = run(&[("setup.py", setup_py)], &[]);
    let package = &facts.packages[0];
    assert_eq!(&*package.name, "toolkit");
    assert_eq!(package.evidence.confidence, Confidence::Heuristic);
    assert_eq!(
        deps(&facts),
        [
            ("click".to_owned(), DepKind::Normal),
            ("requests".to_owned(), DepKind::Normal),
            ("pytest".to_owned(), DepKind::Dev),
        ]
    );
    let cli = &facts.deployables[0];
    assert_eq!(
        (&*cli.name, cli.kind, cli.kind_confidence),
        ("tk", ContainerKind::Cli, Confidence::Heuristic)
    );
    assert_eq!(cli.evidence.lines.map(|l| l.start), Some(11));

    let cfg = "[metadata]\nname = cfgtool\n\n[options]\ninstall_requires =\n    attrs\n\n[options.entry_points]\nconsole_scripts =\n    cfgtool = cfgtool:main\n";
    let facts = run(&[("setup.cfg", cfg)], &[]);
    assert_eq!(&*facts.packages[0].name, "cfgtool");
    assert_eq!(
        facts.deployables[0].kind_confidence,
        Confidence::Guess,
        "a script without click or typer"
    );
}

#[test]
fn pipfile_dev_packages_are_dev_and_a_broken_file_is_a_note() {
    let facts = run(
        &[
            (
                "Pipfile",
                "[packages]\nflask = \"*\"\n\n[dev-packages]\npytest = \"*\"\n",
            ),
            ("tools/pyproject.toml", "[project\n"),
        ],
        &[],
    );
    assert_eq!(
        deps(&facts),
        [
            ("flask".to_owned(), DepKind::Normal),
            ("pytest".to_owned(), DepKind::Dev),
        ]
    );
    assert_eq!(facts.notes.len(), 1);
    assert_eq!(facts.packages.len(), 1);
}

#[test]
fn local_paths_and_workspace_sources_name_members() {
    let facts = run(
        &[
            (
                "pyproject.toml",
                "[project]\nname = \"root\"\ndependencies = [\"core\"]\n\n[tool.uv.workspace]\nmembers = [\"libs/*\"]\n\n[tool.uv.sources]\ncore = { workspace = true }\n",
            ),
            (
                "libs/core/pyproject.toml",
                "[project]\nname = \"core\"\ndependencies = []\n",
            ),
            ("api/requirements.txt", "-e ../libs/core\n./missing\n"),
        ],
        &[],
    );
    let root = facts.packages.iter().find(|p| &*p.name == "root").unwrap();
    assert!(root.workspace_root);
    assert_eq!(root.deps[0].member_root.as_deref(), Some("libs/core"));
    let api = facts.packages.iter().find(|p| &*p.name == "api").unwrap();
    assert_eq!(
        api.deps.len(),
        1,
        "a path that holds no package is left out"
    );
    assert_eq!(&*api.deps[0].name, "core");
    assert_eq!(api.deps[0].member_root.as_deref(), Some("libs/core"));
}

#[test]
fn what_a_test_folder_needs_is_no_package() {
    let facts = run(
        &[
            (
                "pyproject.toml",
                "[project]\nname = \"mylib\"\ndependencies = [\"requests\"]\n",
            ),
            ("tests/requirements.txt", "pytest\npsycopg2\n"),
            ("services/api/test/requirements.txt", "redis\n"),
            ("tests/tool/pyproject.toml", "[project]\nname = \"tool\"\n"),
        ],
        &[],
    );
    let names: Vec<&str> = facts.packages.iter().map(|p| &*p.name).collect();
    assert_eq!(
        names,
        ["mylib", "tool"],
        "a declared name is still a package"
    );
    assert!(
        deps(&facts)
            .iter()
            .all(|(n, _)| n != "psycopg2" && n != "redis"),
        "{:?}",
        deps(&facts)
    );
}
