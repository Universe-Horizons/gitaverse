# gitaverse-ui-architecture parity

Rust-only (no TypeScript component): the Architecture view of a repository or folder tab ([ADR-0009](../../docs/management/decisions/0009-repository-architecture.md)), as ui-spec.md sections 0, 2 to 7 and 15 of the feature describe it. It ports no TypeScript component and has no TS test file rows. Everything it shows is computed by `gitaverse_ui_model::architecture`; the views lay out, paint and call the store.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `ArchitectureView` (`src/view.rs`) | the shell: the split with the outline and Details, the pane head (seven tabs, Refresh, Save with its dot, Export, the live region), the whole-view states (first time, reading with Stop, failed with Try again, nothing found) and the lines under the head (reading, failed, stale, cuts, a saved file from a newer Gitaverse, a saved file that cannot be read), the thin bar (Environment, the Of menu, "Tests and dev dependencies", Motion), the legend and the privacy line; the Tab order in groups (head, canvas, legend, corner controls, outline, Details) | `tests/views.rs` |
| `ArchDiagram` (`src/diagram.rs`, `src/diagram/`) | the Overview's cards, the canvas of Context, Containers, Components, Data and CI/CD (cards at the layout's rectangles or a transition's frame, opacities from the highlight's fade, links painted from paths built once per layout, labels, layer backgrounds, lane headings, group nodes, the corner controls), pan, Ctrl+wheel zoom, the glide of Fit and the zoom keys, the canvas keys, and the Flows tab | `tests/views.rs` |
| `ArchDots` (`src/dots.rs`) | the dots along the links, over the diagram beside it, with the view's only timer: kept while dots run, the window is active and the view is shown; it rests ten seconds after the last touch | `tests/views.rs` |
| `ArchOutline` (`src/outline.rs`) | the filter box, the sections with counts and the virtualised rows, one tab stop with the tree's keys; a row selects its part, lights it while pointed at or while the keyboard is on it, and names the diagram that draws it | `tests/views.rs` |
| `ArchDetails` (`src/details.rs`) | the selection's header, attributes, evidence (a row opens its excerpt: the cited lines on `accent_soft`, "names only", Open file, Copy path:line), relations and notes; the hint without a selection | `tests/views.rs` |
| `color_tag`, `PaintedDot` | what the tests read back: a colour as `#rrggbb`, a painted dot | `tests/views.rs` |

The outline, the diagram and Details are embedded cached (`Entity::cached`) and observe the store themselves; a tick of the dots renders the dots and the shell only (`a_tick_renders_only_the_dots_and_an_idle_diagram_rests`).
