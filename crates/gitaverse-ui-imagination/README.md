# gitaverse-ui-imagination

Imagination is a Sketchbook-style drawing space for each repository. You draw with a pen
(Wacom or another tablet) or a mouse, and browse the repository's drawings, grouped into
ideas. Everything lives in a hidden `.imagination/` folder at the repository root. That folder
is committed with the code, so the file format is deterministic and easy to read in a diff.

The crate does not depend on the app shell. `ImaginationView::new(repo_root, fs, window, cx)` is
a GPUI view that holds both the gallery and the editor; `fs` is the file access it reads and
writes through (see "Where the I/O lives"). In the app it is the content of an Imagination tab
(toolbar button, palette, Ctrl+Shift+D; [docs/documentation/imagination.md](../../docs/documentation/imagination.md)).

## Running it on its own

```text
cargo run -p gitaverse-ui-imagination --example sketch -- /path/to/repo [--new]
```

`--new` creates a drawing, opens it straight away and prints the pen-pressure status to
stderr. It is a smoke check, for example under `xvfb-run`. The example writes through the OS
port, as the app does.

A debug build of this crate is slow at rasterizing. For real drawing, build this crate
optimized without rebuilding GPUI:
`--config 'profile.dev.package.gitaverse-ui-imagination.opt-level=3'`.

## v1 features

- **Brushes:** pencil, ink pen, marker, soft airbrush and eraser. Each brush keeps its own size
  and opacity. There is an HSV colour wheel with recent colours, and an eyedropper (I, or hold
  Alt).
- **Undo and redo:** unlimited within a session, with a 64 MiB budget for the history. Strokes
  are vector data, so the budget covers several hundred thousand points.
- **Layers:** add, delete, show or hide, move up or down, rename (double-click the name) and set
  the opacity of each layer.
- **Canvas:** pan (Space+drag, the middle button, or two-finger scroll), zoom (the wheel or
  Ctrl+=/-), rotate (Shift+Space+drag or Shift+wheel), fit (F) and a Y-axis symmetry ruler (Y).
  A mirrored stroke is stored as a second stroke.
- **Gallery:** thumbnails; create, open, rename, delete and move drawings between ideas (one
  level of folders). Each card says how many commits changed the drawing and shows an
  "Uncommitted" badge when its folder has uncommitted changes.

### Shortcuts

The map is `gitaverse_ui_model::keyboard::imagination` (rust-coding-standards.md §15.3), so the
app's shortcut sheet lists it; `keys` turns its commands into the editor's. The keys act only
while the view has keyboard focus, and each key the view runs is stopped there.

| Key | Action |
|---|---|
| B | Brush; press again to cycle pencil → ink → marker → airbrush |
| P / N / M / A / E | Pencil / ink pen / marker / airbrush / eraser |
| I, or hold Alt | Eyedropper |
| G | Paint bucket |
| H | History panel |
| Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y | Undo / redo |
| [ / ] | Smaller / larger brush |
| Space+drag / Shift+Space+drag | Pan / rotate |
| F or Ctrl+0, 0 | Fit; reset the rotation |
| Y | Symmetry ruler |
| Ctrl+Shift+N | New layer |
| Ctrl+S | Save now |
| Esc | Cancel the current stroke, or go back to the gallery (saving first) |

## Since v1

- **History** (H, `view::history`): the commits that changed the open drawing (git log over its
  `drawing.json`, following renames), each with its summary, author, date and a thumbnail of
  that version, and a "Working copy" entry when there are uncommitted changes or unsaved edits.
  Choosing a version compares it with the one before (or with any other, "Compare against"):
  `diff::diff_drawings` matches strokes by their canonical line (`format::stroke_line`) as a
  multiset and lists the layer changes; `diff::render_compare` draws the newer version dimmed,
  removed strokes as red ghosts and added ones over a green halo. "Restore this version" is one
  undoable edit (`history::Edit::Replace`), saved as an ordinary uncommitted change.
- **Paint bucket** (G, `fill`): a scanline flood fill at the clicked pixel over the active
  layer's pixels or the visible layers composited, with a tolerance (the largest difference of
  the premultiplied channels), grown one pixel into the anti-aliased edge it stopped at. It is
  stored as a fill line of the layer's `strokes` (see "Storage format") and is one undo step.
- **Export PNG** (`view::export`, `export`): the visible layers flattened at 1× or 2×, on the
  paper or transparent, to a file chosen with GPUI's save dialog (`App::prompt_for_new_path`).
  Strokes are drawn again at the export's scale, not scaled as pixels.
- **Drawings in the diff pane:** `gitaverse-ui-diff` shows a changed `drawing.json` (and any
  PNG) as before and after pictures with "Open in Imagination"; it draws them with
  `export::ThumbnailRenderer`, which `gitaverse-desktop` injects as the view model's
  `imagination::DrawingRenderer`.
- **Tool icons:** the tool rail's pencil, ink pen, marker, airbrush, eraser and paint bucket are
  SVG icons of the theme (`gitaverse_ui_theme::IconName::Brush*`, `PaintBucket`), drawn in the
  Material Symbols em box and weight; their accessible names are unchanged ("Pencil (P)", ...).

## Storage format

```text
.imagination/
  <drawing>/drawing.json        vector data
  <drawing>/preview.png         thumbnail, 512 px on the long side, RGB
  <idea>/idea.json              marks an idea folder and keeps it in git when empty
  <idea>/<drawing>/...
```

- **Names:** the folder name is the drawing's name. Renaming a drawing renames its folder, and
  git records that as a pure rename. Names are checked so they work on Linux, macOS and Windows.
- **`drawing.json` fields:** `format` (`"gitaverse-imagination-drawing"`), `version` (1),
  `width`, `height`, `background` (`#rrggbb`) and `layers`, listed bottom first. The array order
  is the stacking order. Each layer has `name`, `visible`, `opacity` and `strokes`. Each stroke
  has `brush` (`pencil|ink|marker|airbrush|eraser`), `color`, `size` (the diameter at full
  pressure), `opacity` and `points`.
- **Points:** each point is `[x, y, pressure]`, or `[x, y, pressure, tilt_x, tilt_y]` with tilt
  from -1 to 1.
- **Determinism:** the writer is hand-written, not serde's pretty printer. Keys come in a fixed
  order with two-space indentation, and there is **one stroke per line**. Coordinates and sizes
  are rounded to 2 decimals; pressure, tilt and opacity to 3. Numbers have no trailing zeros, and
  `-0` is written as `0`. Values are rounded the moment a stroke is committed, so what is in
  memory, what is on disk and what is read back are equal. Saving twice gives identical bytes,
  and so does a save–load–save round trip; tests check both.
- **Safe writes:** every file is written to a hidden temporary sibling and then renamed into
  place (the OS port's `write_file_atomic`).
- **Versions:** a file whose `version` is newer than this build is refused when opening. Before
  a save overwrites a file, the file's version is checked again, so a newer drawing is never
  replaced by an older format. Unknown fields in a file of the same version are ignored.
- **Erasing:** the eraser stores ordinary strokes, drawn with `destination-out`. Erasing is
  vector data too and can be undone.
- **Fills:** a paint-bucket fill is a line of the layer's `strokes`, in drawing order, with a
  `fill` key (the colour) in place of `brush`:

  ```json
  {"fill": "#e8b04a", "opacity": 1, "seed": [120, 340], "tolerance": 0.2, "sample": "layer", "region": [96, 300, 64, 80], "runs": [0, 40, 24, 40, 24, 4952]}
  ```

  `region` is the bounding box `[x, y, width, height]`; `runs` alternate between pixels left
  alone and pixels painted, in row-major order over the box, starting with pixels left alone.
  A trailing run of pixels left alone is not written and no other run is empty, so a region has
  one encoding (`model::FillRegion::from_mask`); a whole 2560 × 1600 canvas is `[0, 4096000]`.
  `seed`, `tolerance` and `sample` record how the fill was made; the runs are what is drawn, so
  the fill renders the same whatever the layers under it became. The reader checks that the box
  fits the canvas and the runs fit the box. Fills did not bump `version`: a build without them
  refuses the file (a stroke without `brush` is invalid) rather than misreading it, and so never
  overwrites it.

**Where the I/O lives.** The crate does no file I/O itself. It goes through
`gitaverse_ui_model::imagination::ImaginationFs`, an asynchronous contract in the view model
(like `GitBridge`), because view crates may not depend on the ports (rust-coding-standards.md
§15.1). `gitaverse-ui-repo`'s `PortImaginationFs` implements it over
`gitaverse_ports::FileSystemPort` (the OS adapter's atomic writes, retries and long paths), and
`gitaverse-desktop` injects it. `MemoryImaginationFs` serves the demo repository and the tests.
Every operation is awaited in a task; serialization, PNG encoding, writes and thumbnail decoding
run on GPUI's background executor.

The git history comes the same way, through `gitaverse_ui_model::imagination::ImaginationGit`
(one repository's `history` following renames, `read_at` and `uncommitted`): the app passes the
view model's `BridgeImaginationGit` over its `GitBridge` (`gitaverse-ui-repo` answers with the
core's `history.file`, `blob.read` and `status.get`), the demo and the tests a
`MemoryImaginationGit`. Versions are parsed, diffed and drawn on the background executor. Unsaved edits are written when the view is released (its tab
closes) and when the app quits.

## Rendering and memory

Strokes are rasterized with tiny-skia. Each stroke is a Catmull-Rom curve through its samples,
walked in steps proportional to the brush radius, with a dab at each step. The dab's radius and
alpha come from the pressure. There are two kinds of brush:

- **Solid brushes** (ink, marker, eraser): all of a stroke's dabs form one path, filled once.
  Overlaps do not darken, and the stroke opacity applies to the whole stroke.
- **Built-up brushes** (pencil, airbrush): dabs are blended one at a time into a scratch buffer
  the size of the stroke's bounds.

Input is smoothed with a one-euro filter.

**Layer cache** (`cache.rs`). Memory does not depend on the number of layers. The cache holds:

- `below`: the paper and every layer under the active one, composited;
- `layer`: the active layer alone;
- `above`: every layer over the active one;
- while drawing, a `display` buffer and a `live` scratch buffer.

That is at most 5 canvas buffers, whether the drawing has 1 layer or 100. A new stroke is drawn
straight onto `layer`. Hiding a lower layer rebuilds only `below`. The live stroke is drawn
incrementally, and only the changed rectangle of `display` is recomposited. The viewport keeps
the layers under and over the active one at view resolution, so a frame during a stroke costs
one transformed draw of the active layer.

**Measured** with `cargo test -p gitaverse-ui-imagination --test memory -- --nocapture`. The
drawing is 2560×1600 with 10 layers, 2,000 strokes (about 109,000 points) and a mix of all
brushes. The test builds the cache, draws a live stroke, composites a 1600×1000 frame and
renders the thumbnail.

| What | Size |
|---|---|
| Layer cache | 78 MiB (5 × 15.6 MiB) |
| Viewport buffers | 18 MiB |
| Frame image handed to GPUI | 6 MiB |
| `drawing.json` | 2.8 MiB |
| `preview.png` | 356 KiB |
| **Peak RSS of the test process (VmHWM)** | **≈106 MB**, from a 3.4 MB baseline |

The test fails if the peak goes above 400 MiB.

**Fill.** `tests/fill_memory.rs` fills a whole 2560 × 1600 canvas through the editor. The fill
works on two bit masks (500 KiB each) and a stack of one entry per run of pixels; the peak RSS
grows by the active layer's buffer, which the first fill writes in full (about 16 MiB), and less
than 8 MiB more. It takes about 2 s in an unoptimized test build and milliseconds optimized;
`fill.rs` also bounds the region's encoding (two numbers) and the time.

**History thumbnails and exports** are drawn without the layer cache (`export::render_flat`):
the strokes are scaled as vectors, so a 160 px thumbnail needs one small buffer, and an export at
2× one buffer of the export's size (and one more while a translucent or erased layer is drawn).

## Pen pressure

GPUI's pointer events carry no pressure or tilt (gpui-pre 0.3.9). `MousePressureEvent` is only
for the macOS Force Touch trackpad, and a Wacom pen arrives as plain mouse events. Pressure
therefore comes from a `pressure::PressureSource` that runs beside GPUI. Its samples are kept
at physical window positions, and each GPUI pointer event takes the newest sample within a few
pixels and at most 150 ms old (`pressure::match_sample`).

**X11: `pressure::x11::XInputPressure`.** This is a second, pure-Rust X connection (x11rb). It
gets GPUI's X window id from `raw-window-handle`, which `gpui::Window` implements. It then:

- selects only XI2 `Motion`, `Hierarchy` and `DeviceChanged` events on that window, for all
  devices. Unlike button presses, more than one client may select motion events, so GPUI's own
  selection is untouched;
- finds tablet devices through `XIQueryDevice`: a tablet is a device with a valuator labelled
  `Abs Pressure`, and the axis labels are looked up as atoms;
- decodes `Abs Pressure`, `Abs Tilt X` and `Abs Tilt Y` from each event's valuator mask, and
  normalizes them with the valuator min/max.

Events are read without blocking whenever GPUI delivers a pointer event. A sample is matched to
the GPUI event by position (XI2 coordinates are physical pixels, GPUI's are logical) and by age
(at most 150 ms). The decoding is a pure module (`pressure::xi2`), unit-tested with synthetic
valuator data.

If there is no `DISPLAY`, no XInput 2.0 or no tablet, or the connection is lost, the source
returns nothing and the editor falls back to simulation. It never panics.

**macOS: `pressure::macos::AppKitPressure`.** A pen's `NSEvent`s carry `pressure`, `tilt` and,
in proximity events, `pointingDeviceType` (pen tip or eraser), but GPUI drops them. When the
first drawing is opened, the source installs an `NSEvent` local monitor for the window
(crate `gitaverse-ui-macos-pen`, the workspace's one exception to "no unsafe code",
[ADR-0008](../../docs/management/decisions/0008-macos-pen-unsafe-exception.md)). It watches
left-button and hover mouse events, `tabletPoint` and `tabletProximity` events. AppKit calls the
monitor on the main thread before GPUI sees the event, and the monitor returns every event
unchanged. Closing the tab drops the source, which removes the monitor. The conversion is the
pure module `pressure::appkit`, unit-tested on Linux:

- a sample's `locationInWindow` (points from the bottom-left) is flipped with the content
  view's height, as GPUI does, and multiplied by the window's backing scale;
- pressure is clamped to 0–1, and tilt to -1–1 with y negated, so positive y leans towards the
  user as on X11. Tilt is written only once the pen has reported a non-zero tilt since it came
  near the tablet;
- a pen is near between its entering and leaving proximity events. A tablet sample while
  nothing is near counts as the pen coming near. A plain mouse or trackpad event means no pen
  is near, because a leaving event can go to another application;
- while the pen's **eraser end** is near, the editor switches to the eraser, and the rail shows
  it. When the eraser end leaves, the previous tool comes back, and so does the brush B returns
  to. If you choose another tool in the meantime, your choice is kept.

The status line says what macOS detected, for example `Pen pressure: macOS tablet, pen tip,
pressure 0.42, tilt 0.10 -0.25`, or `macOS tablet events, no pen near the tablet; simulated
from speed`. If the monitor cannot be installed, it shows the reason and pressure is
simulated.

**Fallback: `VelocityPressure`.** Without a tablet (on macOS: with no pen near it), and on
Wayland and Windows, pressure is simulated from pointer speed: slow is heavy, fast is light,
and each stroke starts with a short taper. The editor's top bar shows which source is in use.

**Real pressure on Wayland and Windows needs a GPUI patch.** GPUI would have to forward
`zwp_tablet_tool_v2` pressure and tilt (Wayland) or `WM_POINTER` / `POINTER_PEN_INFO`
(Windows).

**Status:** the X11 side channel is implemented and its decoding is unit-tested. Under
`xvfb-run`, `--example sketch -- <dir> --new` connects, queries XI 2 and selects events on
GPUI's window, then reports "no tablet found" and simulates pressure. It has not been tried
with a real tablet, because none was attached during development. The macOS source is
type-checked and linted for `aarch64-apple-darwin` from Linux, and its conversion is
unit-tested, but it has not run on a Mac yet. The tilt direction and whether every Wacom driver
sends the proximity events are still to be confirmed with the plan below.

### Manual test on macOS with a Wacom tablet

Build and run the app (`cargo desktop`) or the example
(`cargo run -p gitaverse-ui-imagination --example sketch -- /path/to/repo --new`), with the
tablet driver installed, and open a drawing.

1. **Monitor installed.** With the pen away from the tablet, the top bar reads
   `Pen pressure: macOS tablet events, no pen near the tablet; simulated from speed`. If it
   reads `simulated from speed (…)`, the reason is in brackets; report it.
2. **Proximity.** Bring the pen tip near the tablet without touching it and move it. The
   status changes to `macOS tablet, pen tip`. Lift the pen away: it goes back to "no pen near
   the tablet".
3. **Pressure changes the width.** Choose the ink pen (N) at a large size (`]`). Draw one slow
   stroke, pressing lightly, then harder, then lightly. The line gets thin, thick, thin, and
   the status shows the pressure changing. Repeat quickly: the width still follows the
   pressure, not the speed.
4. **Tilt is read.** Hold the pen straight and then tilted left, right, towards you and away
   from you while drawing. The status shows `tilt x y`: x is negative to the left and
   positive to the right; y should be positive towards you. If y has the opposite sign, report
   it. Save (Ctrl+S): the stroke's points in `.imagination/<drawing>/drawing.json` have five
   values, `[x, y, pressure, tilt_x, tilt_y]`.
5. **Eraser end.** Choose the marker (M), then turn the pen round and bring the eraser end
   near the tablet. The rail switches to the eraser and the status says `eraser end`. Rub over
   a stroke: it is erased, and the eraser follows the pressure. Turn the pen back: the marker
   is selected again. Then try it with the eyedropper (I) chosen. After turning back, I is
   selected and B still returns to the last brush.
6. **Kept choice.** With the eraser end near, click the pencil in the rail. Turn the pen back:
   the pencil stays.
7. **Mouse and trackpad still work.** Put the pen away and draw with a mouse or the trackpad.
   Strokes appear, and the status goes back to "no pen near the tablet; simulated from speed".
   Slow strokes are thicker than fast ones. Pan (Space+drag), zoom and the eyedropper work as
   before.
8. **Retina and window size.** Repeat step 3 on a Retina display and on an external non-Retina
   display, and after resizing the window. The stroke stays under the pen tip, and the
   pressure is applied: the status shows a pressure value, not "no pen sample yet".
9. **Clean close.** Close the Imagination tab and open it again, then draw with the pen. The
   app does not crash and pressure still works, so the monitor was removed and installed
   again.
