# gitaverse-arch-model parity

Rust-only (no TypeScript package): the model of a repository's architecture ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md), `docs/management/rust-port-plan.md` §2). It ports no TypeScript module and has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `ids::ElementId` | `<prefix>:<key>` ids built from natural keys: one constructor per element kind, percent-encoded parts, long keys cut with an FNV-1a hash, `parse`, `mermaid_id` | `tests/ids.rs` |
| `model` | the records of the model (`ArchModel` and its parts), serialised in camelCase | `tests/document.rs` (the golden `tests/golden/document/shop.expected.json`) |
| `facts` | the facts detectors return (`Facts`, `TreeEntry`, `SourceFile`, `Wanted`) | used by the detector crates' tests |
| `tone::Tone` | which of the ten kinds colours a part: `tone_of`, `tone_of_container`, `tone_of_external`, `layer_tone` | `tests/tone.rs` |
| `canonical` | `canonicalize`, `validate`, `guard_matched` | `tests/canonical.rs`, `tests/props.rs` |
| `document` | `ArchDocument` (`to_json`, `from_json`), `apply_overrides`, export preferences, `carry_flows`, `same_architecture`, `summary` | `tests/document.rs` |
| `diff` | `diff`, `with_removed`: new, changed, removed and moved elements by semantic attributes; `changes`: `diff` with the flows found by Claude (`Origin::Model`) never new, changed or removed | `tests/diff.rs`, `tests/props.rs` |
| `names::with_names` | the names of a model's parts in place of their ids in a value of the diff (the export and the view model both call it) | `src/names_tests.rs` |

`tests/support/mod.rs` builds the shared model: a small shop with every kind of element and all ten tones. The golden document is re-recorded with `GOLDEN_RECORD=1 cargo test -p gitaverse-arch-model --test document`; review the diff.

Deviations from the design (`design.md` §5.2 says every list is sorted): a flow's participants (the columns of its sequence diagram), the steps of a flow and of its branches, and a job's steps keep their order, because they are sequences; an entity's fields are sorted with the primary-key fields first, then by name.
