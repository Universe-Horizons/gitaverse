# gitaverse-arch-export parity

Rust-only (no TypeScript package): part of the repository architecture feature ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md), `docs/management/rust-port-plan.md` §2). It ports no TypeScript module and has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `render` | the generated region: the legend, "What changed since …" (with `Changes`), system context, containers and deployment (one diagram per environment and what differs between them), components (one diagram per container, a subgraph per layer, at most 25 nodes, transitive reduction, development links left out), data model, key flows, CI/CD; evidence tables and notes | `tests/golden.rs` (`tests/golden/render/*.expected.txt`), `tests/colour.rs`, `tests/changes.rs`, `tests/links.rs`, `tests/stability.rs`, `src/text_tests.rs` |
| `doc_color`, `DocColor` | the one colour table (fill, border, text per tone) and, beside it, the four status colours | `src/color_tests.rs` (the one test that pins the values) |
| `plan_export`, `FileWrite`, `FileChange`, `ExportTarget` | the files an export writes: the region replaced or appended, a new document with a README link line, bytes outside the markers kept, refused markers | `tests/plan.rs`, `src/plan_tests.rs` |
| `choose_target` | the saved preference, else a short README without link markers, else `docs/architecture.md` | `tests/plan.rs` |
| `lint`, `LintIssue` | the rules of the Mermaid blocks: keyword, balance, node ids, quotes in labels, defined classes, six-digit colours, `linkStyle` indexes, size | `src/lint_tests.rs`, `tests/lint.rs` |

The fixtures are hand-written models in `tests/fixtures/*.model.json` (`shop`, `shop-before`, `workspace`, `empty`). The golden documents are stored as `.txt` so that `cargo xtask check-docs` does not read them as Markdown; they are re-recorded with `GOLDEN_RECORD=1 cargo test -p gitaverse-arch-export --test golden`; review the diff and read each document as a person reads the diagrams.

The colours are the proposal of decision J15 (`ui-spec.md` §15.1); a change of the palette is one edit of the table in `src/color.rs`, of its pinning test, and a new recording of the golden files.

Deviations from the brief:

- The legend is a `flowchart LR` whose nodes are chained by links that are not drawn (`~~~`): without them Mermaid stacks unlinked nodes of a left-to-right flowchart in one tall column. The chains make rows of five kinds, then a row of "inferred" and the statuses.
- Components that no container holds get one more diagram, "Not part of a container", instead of being left out.
- A development-only dependency is a `DependsOn` relation labelled `dev` or whose id ends in the discriminator `#dev` (design.md §6.5, rule 2).
