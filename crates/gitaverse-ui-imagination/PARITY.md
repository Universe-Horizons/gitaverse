# gitaverse-ui-imagination parity

Rust-only (no TypeScript package): Imagination, the per-repository sketchbook (feature F-194, `docs/documentation/imagination.md`). It has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `model`, `format` | drawings, layers and vector strokes and fills (`FillRegion`: run lengths over a bounding box); the deterministic `drawing.json` writer and its reader (versions, unknown fields, fill lines checked against the canvas) | `src/format.rs`, `src/model.rs` |
| `fill` | the paint bucket: scanline flood fill over the active layer or every layer, tolerance, one-pixel growth into anti-aliased edges, bit masks | `src/fill.rs` (outline, gradient tolerance, growth, a whole 2560 × 1600 fill bounded in time), `tests/fill_memory.rs` (peak RSS of a whole-canvas fill through the editor) |
| `diff` | `diff_drawings` (strokes matched by their canonical line as a multiset; layer changes) and the compare picture | `src/diff.rs` |
| `export` | flattening without the cache at any scale: PNG export (1×, 2×, transparent), history thumbnails, `ThumbnailRenderer` (the view model's `DrawingRenderer`) | `src/export.rs` |
| `storage::Library` | the `.imagination/` folder through the injected `gitaverse_ui_model::imagination::ImaginationFs` (asynchronous): catalog, create, rename, move, delete, save; names valid on every desktop platform; never replaces a newer format | `src/storage.rs` (over `MemoryImaginationFs`) |
| `raster`, `cache`, `viewport`, `preview`, `smoothing`, `transform`, `history`, `color` | rasterising with tiny-skia, the bounded layer cache, the view's frame, thumbnails, the one-euro filter, pan/zoom/rotation, undo with a memory budget, HSV colour | each module's unit tests; `tests/memory.rs` (peak RSS bound) |
| `editor::Editor` | the canvas editor's state machine (no GPUI): strokes, the paint bucket (`fill_at`), restoring a version (`replace_drawing`, one `history::Edit::Replace`) | `src/editor.rs` |
| `pressure` | the X11 `XInput2` side channel on GPUI's window and the speed-based fallback | `src/pressure/*.rs` (valuator decoding on synthetic data, fallback) |
| `keys` | the editor's commands over the view model's map (`gitaverse_ui_model::keyboard::imagination`) and the brush cycle of B | `src/keys.rs` |
| `demo` | the demo repository's two drawings, seeded into an in-memory folder, and their made-up history (`seed_history` into a `MemoryImaginationGit`: a move into an idea, brighter stars) | `src/demo.rs` |
| `view::ImaginationView` | the gallery (git badges: commit counts, "Uncommitted") and the editor; the History panel, compare and restore (`view::history`); the paint bucket's panel; the export popover and the save dialog (`view::export`); `open_repo_path` for "Open in Imagination"; every file and git operation is awaited in a task; unsaved edits are saved on release and on quit | `tests/view.rs`, `tests/view_history.rs` (headless GPUI over `MemoryImaginationFs` and `MemoryImaginationGit`; the save dialog through `simulate_new_path_selection`) |

Integration: `gitaverse-desktop` shows the view in an Imagination tab and injects `gitaverse-ui-repo`'s `PortImaginationFs` (over `FileSystemPort`) and the view model's `BridgeImaginationGit` over the window's `GitBridge` (the demo gets a seeded `MemoryImaginationGit`); it hands `export::ThumbnailRenderer` to the diff pane. The canvas keys run only while the view has focus and are listed in the shortcut sheet. The real-git side of the history (renames, versions, a restore as an uncommitted change) is tested in `gitaverse-ui-repo`'s `tests/history_int.rs`.

Deviations since v1: the tool rail's brush icons are the theme's SVG icons instead of strokes rasterised at run time (`EditorPane::brush_icons` is gone); a fill is a `Stroke` with `fill` set rather than a new enum of layer items, so undo, the cache and the diff treat it as any stroke.

Deviation from the crate as first written: the in-crate `storage::ImaginationFs` trait and its `std::fs` implementation (`StdFs`) are gone; the synchronous `save_now` on drop became `flush`, run from the view's release and quit hooks.
