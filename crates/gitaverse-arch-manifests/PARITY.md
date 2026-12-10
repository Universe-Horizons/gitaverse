# gitaverse-arch-manifests parity

Rust-only (no TypeScript package): part of the repository architecture feature ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md), `docs/management/rust-port-plan.md` §2). It ports no TypeScript module and has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `wanted` | which files the detectors read, and why: manifests, deployment files, workflows; never under `node_modules`, `target`, `dist`, `build`, `vendor` or `.git`, and the manifests of the later ecosystems never under `venv`, `.venv` or `site-packages`; 1 MiB each | `src/files_tests.rs`, `tests/props.rs` |
| `detect` | runs the detectors (`cargo`, `npm`, `dockerfile`, `compose`, `procfile`, `hosting`, `github-actions`, `python`) and returns their facts with evidence, `detectors` and `not_found` | `tests/golden.rs` (every case under `tests/golden/<detector>/<case>/`), `tests/props.rs` |
| `cargo` (private) | workspaces (members, exclude, `[workspace.dependencies]`), a package per `[package]`, dependencies of every table (target tables included) with the member they name, binaries as Cargo finds them, their kind from the framework they use, test programs counted in one note | `tests/golden/cargo/` |
| `npm` (private) | npm and pnpm workspaces, a package per `package.json`, dependencies with the workspace member they name, deployables and their kind from their frameworks | `tests/golden/npm/` |
| `python` (private) | a package per directory with `pyproject.toml` (PEP 621, Poetry, uv workspaces and sources), `requirements*.txt`, `Pipfile`, `setup.cfg` or `setup.py` (the last two by a tolerant scan); dependencies by their distribution name with their kind (development files, groups and extras; build requirements) and the local member they name; deployables from Django, the API frameworks and the worker libraries (`web` and `worker` when both), else one per console script | `src/python_tests.rs`, `tests/golden/python/` |
| `dockerfile` (private) | instructions with continuations, stages and here-documents; the final stage's base image, ports, command, and the names of `ENV` and `ARG` | `src/dockerfile_tests.rs`, `tests/golden/dockerfile/` |
| `compose` (private) | services (build, image, container ports, `depends_on`, environment names, command, replicas) and the file's variant | `src/compose_tests.rs`, `tests/golden/compose/` |
| `procfile`, `hosting` (private) | Procfile processes; the platform and region of `fly.toml`, `vercel.json`, `netlify.toml`, `render.yaml` | `src/procfile_tests.rs`, `tests/golden/procfile/`, `tests/golden/hosting/` |
| `github_actions` (private) | workflows: triggers in their three forms, jobs, `needs`, environments, recognised steps, `env:` and secret names | `src/github_actions_tests.rs`, `tests/golden/github-actions/` |
| `yaml`, `toml_doc`, `json_doc`, `lines`, `paths`, `scan` (private) | the readers: a YAML tree with lines (anchors, merge keys, several documents), TOML and JSON key lines, offsets to lines, path joins and workspace globs, numbered lines, quoted strings and INI entries | `src/*_tests.rs` |

Every golden input that has an environment value holds the word `placeholder-value`; `tests/golden.rs` asserts that no fact contains it, that every evidence points at lines of a file read, and that the order of the files does not change the facts. The cases are re-recorded with `GOLDEN_RECORD=1 cargo test -p gitaverse-arch-manifests --test golden`; review the diff.
