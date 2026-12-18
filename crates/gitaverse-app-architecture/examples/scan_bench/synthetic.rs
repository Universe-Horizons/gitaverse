//! A synthetic folder of projects, laid out like a folder of many repositories kept in a cloud
//! drive (the folder itself is not a repository): small repositories (JavaScript, Rust and
//! Python in turn), each with a build folder that its own `.gitignore` names and a dependency
//! folder the walk never enters, and an Xcode build folder `DerivedData-gestures` at the top,
//! whose dependency checkouts hold manifests, Dockerfiles, compose files and workflows like a
//! real one's.

use std::fmt::Write as _;
use std::path::Path;

use gitaverse_git_fixtures::IsolatedGitEnv;

/// What the generator wrote.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Written {
    /// Every file written.
    pub(crate) files: usize,
    /// The repositories (one per project).
    pub(crate) projects: usize,
    /// The files under the build folders the projects' `.gitignore` files name.
    pub(crate) ignored: usize,
    /// The files under `DerivedData-gestures`.
    pub(crate) derived: usize,
}

/// The dependency checkouts of the Xcode build folder.
const CHECKOUTS: [&str; 4] = ["swift-nio", "grpc-swift", "swift-log", "aws-sdk-swift"];

/// Files of each source folder, and of each project's build folder.
const SOURCES: usize = 15;
const BUILT: usize = 25;

struct Out<'a> {
    root: &'a Path,
    written: Written,
}

impl Out<'_> {
    fn file(&mut self, rel: &str, text: &str) -> Result<(), String> {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.written.files += 1;
        if rel.starts_with("DerivedData-") {
            self.written.derived += 1;
        }
        Ok(())
    }
}

/// A source text of `lines` lines whose first line reads a configuration variable.
fn source(kind: &str, i: usize, k: usize, lines: usize) -> String {
    let mut text = match kind {
        "ts" => format!("export const flag = process.env.FEATURE_{k}_FLAG ?? 'off';\n"),
        "rs" => format!(
            "pub fn flag() -> Option<String> {{ std::env::var(\"FEATURE_{k}_FLAG\").ok() }}\n"
        ),
        _ => format!("FLAG = os.environ.get('FEATURE_{k}_FLAG', 'off')\n"),
    };
    for line in 1..lines {
        let _ = match kind {
            "ts" => writeln!(text, "export const v{line} = '{i}-{k}-{line}';"),
            "rs" => writeln!(text, "pub const V{line}: &str = \"{i}-{k}-{line}\";"),
            _ => writeln!(text, "V{line} = '{i}-{k}-{line}'"),
        };
    }
    text
}

fn javascript(out: &mut Out<'_>, name: &str, i: usize) -> Result<(), String> {
    out.file(
        &format!("{name}/package.json"),
        &format!(
            "{{\n  \"name\": \"{name}\",\n  \"version\": \"1.0.{i}\",\n  \"scripts\": {{ \"start\": \"node dist/index.js\" }},\n  \"dependencies\": {{ \"express\": \"^4.19.0\", \"pg\": \"^8.11.0\", \"redis\": \"^4.6.0\" }}\n}}\n"
        ),
    )?;
    out.file(
        &format!("{name}/src/index.ts"),
        "import express from 'express';\nimport { Pool } from 'pg';\nconst app = express();\nconst db = new Pool({ connectionString: process.env.DATABASE_URL });\napp.get('/health', (_req, res) => res.send('ok'));\napp.post('/orders', async (_req, res) => { await fetch('https://api.stripe.com/v1/charges'); res.send('ok'); });\napp.listen(Number(process.env.PORT ?? 3000));\n",
    )?;
    for k in 0..SOURCES {
        out.file(
            &format!("{name}/src/routes/r{k}.ts"),
            &source("ts", i, k, 40),
        )?;
    }
    out.file(
        &format!("{name}/Dockerfile"),
        "FROM node:20-alpine\nWORKDIR /app\nCOPY . .\nRUN npm ci\nEXPOSE 3000\nCMD [\"npm\", \"start\"]\n",
    )?;
    out.file(
        &format!("{name}/docker-compose.yml"),
        "services:\n  api:\n    build: .\n    ports: [\"3000:3000\"]\n    environment:\n      DATABASE_URL: postgres://db/app\n    depends_on: [db, cache]\n  db:\n    image: postgres:16\n  cache:\n    image: redis:7\n",
    )?;
    out.file(
        &format!("{name}/.github/workflows/ci.yml"),
        "name: ci\non: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: npm ci && npm test\n",
    )?;
    out.file(&format!("{name}/.gitignore"), "dist/\nbuild/\n")?;
    for k in 0..BUILT {
        out.file(
            &format!("{name}/dist/assets/chunk-{k}.js"),
            &source("ts", i, k, 120),
        )?;
        out.written.ignored += 1;
    }
    out.file(
        &format!("{name}/node_modules/left-pad/package.json"),
        "{ \"name\": \"left-pad\", \"version\": \"1.3.0\" }\n",
    )
}

fn rust(out: &mut Out<'_>, name: &str, i: usize) -> Result<(), String> {
    out.file(
        &format!("{name}/Cargo.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"0.{i}.0\"\nedition = \"2021\"\n\n[dependencies]\naxum = \"0.7\"\nsqlx = {{ version = \"0.7\", features = [\"postgres\"] }}\nredis = \"0.25\"\n"
        ),
    )?;
    out.file(
        &format!("{name}/src/main.rs"),
        "fn main() {\n    let url = std::env::var(\"DATABASE_URL\").unwrap_or_default();\n    println!(\"{url}\");\n}\n",
    )?;
    for k in 0..SOURCES {
        out.file(&format!("{name}/src/m{k}.rs"), &source("rs", i, k, 40))?;
    }
    out.file(&format!("{name}/.gitignore"), "/target\n/out/\n")?;
    for k in 0..BUILT {
        out.file(
            &format!("{name}/out/generated/g{k}.rs"),
            &source("rs", i, k, 120),
        )?;
        out.written.ignored += 1;
    }
    out.file(
        &format!("{name}/target/debug/build/output"),
        "built by cargo\n",
    )
}

fn python(out: &mut Out<'_>, name: &str, i: usize) -> Result<(), String> {
    out.file(
        &format!("{name}/pyproject.toml"),
        &format!(
            "[project]\nname = \"{name}\"\nversion = \"0.{i}.0\"\ndependencies = [\"fastapi\", \"sqlalchemy\", \"celery\", \"redis\"]\n"
        ),
    )?;
    out.file(
        &format!("{name}/app/main.py"),
        "import os\nfrom fastapi import FastAPI\napp = FastAPI()\nDATABASE_URL = os.environ['DATABASE_URL']\n\n@app.get('/health')\ndef health():\n    return 'ok'\n",
    )?;
    for k in 0..SOURCES {
        out.file(&format!("{name}/app/m{k}.py"), &source("py", i, k, 40))?;
    }
    out.file(&format!("{name}/.gitignore"), "build/\n.venv/\n")?;
    for k in 0..BUILT {
        out.file(
            &format!("{name}/build/lib/app/m{k}.py"),
            &source("py", i, k, 120),
        )?;
        out.written.ignored += 1;
    }
    out.file(
        &format!("{name}/.venv/lib/site.py"),
        "# a virtual environment\n",
    )
}

/// The Xcode build folder: each dependency checkout with its manifest, Dockerfile, compose file,
/// workflow and sources, then compiled objects (binary) and dependency files (text) until
/// `files` files are written.
fn derived_data(out: &mut Out<'_>, files: usize) -> Result<(), String> {
    let base = "DerivedData-gestures";
    let start = out.written.derived;
    for pkg in CHECKOUTS {
        let dir = format!("{base}/SourcePackages/checkouts/{pkg}");
        out.file(
            &format!("{dir}/Package.swift"),
            &format!("// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"{pkg}\")\n"),
        )?;
        out.file(
            &format!("{dir}/docker/Dockerfile"),
            "FROM swift:5.9\nWORKDIR /code\nCOPY . .\nRUN swift build\n",
        )?;
        out.file(
            &format!("{dir}/docker/docker-compose.yaml"),
            "services:\n  runtime-setup:\n    image: swift-nio:22.04-5.9\n  test:\n    image: swift-nio:22.04-5.9\n    command: swift test\n",
        )?;
        out.file(
            &format!("{dir}/.github/workflows/main.yml"),
            "name: main\non: [push]\njobs:\n  unit-tests:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n",
        )?;
        out.file(
            &format!("{dir}/scripts/package.json"),
            &format!("{{ \"name\": \"{pkg}-scripts\", \"dependencies\": {{ \"aws-sdk\": \"^2.0.0\" }} }}\n"),
        )?;
        for k in 0..30 {
            out.file(
                &format!("{dir}/Sources/Core/F{k}.swift"),
                &format!("import Foundation\npublic struct F{k} {{ public let url = URL(string: \"https://example.org/{k}\") }}\n"),
            )?;
        }
    }
    let objects = format!(
        "{base}/Build/Intermediates.noindex/Gestures.build/Debug-iphonesimulator/Gestures.build/Objects-normal/arm64"
    );
    let mut k = 0_usize;
    while out.written.derived - start < files {
        let (rel, text) = if k.is_multiple_of(2) {
            (
                format!("{objects}/F{k}.o"),
                "\u{0}\u{0}object\u{0}".repeat(64),
            )
        } else {
            (
                format!("{objects}/F{k}.d"),
                format!("dependencies: /Users/dev/Gestures/Sources/F{k}.swift\n"),
            )
        };
        out.file(&rel, &text)?;
        k += 1;
    }
    Ok(())
}

/// Writes the folder at `root` (which must not exist yet): `projects` repositories (each
/// initialised with `git init` in the isolated `env`) and the Xcode build folder with
/// `derived_files` files.
pub(crate) fn write(
    root: &Path,
    projects: usize,
    derived_files: usize,
    env: &IsolatedGitEnv,
) -> Result<Written, String> {
    if root.exists() {
        return Err(format!("{} exists already", root.display()));
    }
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut out = Out {
        root,
        written: Written::default(),
    };
    for i in 0..projects {
        let name = format!("project-{i:02}");
        match i % 3 {
            0 => javascript(&mut out, &name, i)?,
            1 => rust(&mut out, &name, i)?,
            _ => python(&mut out, &name, i)?,
        }
        let run = env.run(&root.join(&name), &["init", "-q"]);
        if run.code != 0 {
            return Err(format!("git init {name}: {}", run.stderr));
        }
        out.written.projects += 1;
    }
    derived_data(&mut out, derived_files)?;
    Ok(out.written)
}
