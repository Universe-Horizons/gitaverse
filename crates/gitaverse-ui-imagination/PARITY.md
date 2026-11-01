# gitaverse-ui-imagination parity

Rust-only (no TypeScript package): Imagination, the per-repository sketchbook (feature F-194, `docs/documentation/imagination.md`). It has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `model`, `format` | drawings, layers and vector strokes; the deterministic `drawing.json` writer and its reader (versions, unknown fields) | `src/format.rs`, `src/model.rs` |
| `storage::Library` | the `.imagination/` folder through the injected `gitaverse_ui_model::imagination::ImaginationFs` (asynchronous): catalog, create, rename, move, delete, save; names valid on every desktop platform; never replaces a newer format | `src/storage.rs` (over `MemoryImaginationFs`) |
| `raster`, `cache`, `viewport`, `preview`, `smoothing`, `transform`, `history`, `color` | rasterising with tiny-skia, the bounded layer cache, the view's frame, thumbnails, the one-euro filter, pan/zoom/rotation, undo with a memory budget, HSV colour | each module's unit tests; `tests/memory.rs` (peak RSS bound) |
| `editor::Editor` | the canvas editor's state machine (no GPUI) | `src/editor.rs` |
| `pressure` | the X11 `XInput2` side channel on GPUI's window and the speed-based fallback | `src/pressure/*.rs` (valuator decoding on synthetic data, fallback) |
| `keys` | the editor's commands over the view model's map (`gitaverse_ui_model::keyboard::imagination`) and the brush cycle of B | `src/keys.rs` |
| `demo` | the demo repository's two drawings, seeded into an in-memory folder | `src/demo.rs` |
| `view::ImaginationView` | the gallery and the editor; every file operation is awaited in a task; unsaved edits are saved on release and on quit | `tests/view.rs` (headless GPUI over `MemoryImaginationFs`) |

Integration: `gitaverse-desktop` shows the view in an Imagination tab and injects `gitaverse-ui-repo`'s `PortImaginationFs` (over `FileSystemPort`); the canvas keys run only while the view has focus and are listed in the shortcut sheet.

Deviation from the crate as first written: the in-crate `storage::ImaginationFs` trait and its `std::fs` implementation (`StdFs`) are gone; the synchronous `save_now` on drop became `flush`, run from the view's release and quit hooks.
