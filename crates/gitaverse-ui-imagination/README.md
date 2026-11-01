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
  level of folders).

### Shortcuts

The map is `gitaverse_ui_model::keyboard::imagination` (rust-coding-standards.md §15.3), so the
app's shortcut sheet lists it; `keys` turns its commands into the editor's. The keys act only
while the view has keyboard focus, and each key the view runs is stopped there.

| Key | Action |
|---|---|
| B | Brush; press again to cycle pencil → ink → marker → airbrush |
| P / N / M / A / E | Pencil / ink pen / marker / airbrush / eraser |
| I, or hold Alt | Eyedropper |
| Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y | Undo / redo |
| [ / ] | Smaller / larger brush |
| Space+drag / Shift+Space+drag | Pan / rotate |
| F or Ctrl+0, 0 | Fit; reset the rotation |
| Y | Symmetry ruler |
| Ctrl+Shift+N | New layer |
| Ctrl+S | Save now |
| Esc | Cancel the current stroke, or go back to the gallery (saving first) |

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

**Where the I/O lives.** The crate does no file I/O itself. It goes through
`gitaverse_ui_model::imagination::ImaginationFs`, an asynchronous contract in the view model
(like `GitBridge`), because view crates may not depend on the ports (rust-coding-standards.md
§15.1). `gitaverse-ui-repo`'s `PortImaginationFs` implements it over
`gitaverse_ports::FileSystemPort` (the OS adapter's atomic writes, retries and long paths), and
`gitaverse-desktop` injects it. `MemoryImaginationFs` serves the demo repository and the tests.
Every operation is awaited in a task; serialization, PNG encoding, writes and thumbnail decoding
run on GPUI's background executor. Unsaved edits are written when the view is released (its tab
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

## Pen pressure

GPUI's pointer events carry no pressure or tilt on Linux or Windows (gpui-pre 0.3.9).
`MousePressureEvent` is only for the macOS Force Touch trackpad, and a Wacom pen arrives as
plain mouse events. Pressure therefore comes from a `pressure::PressureSource` that runs beside
GPUI.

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

**Fallback: `VelocityPressure`.** Without a tablet, and on Wayland, macOS and Windows, pressure
is simulated from pointer speed: slow is heavy, fast is light, and each stroke starts with a
short taper. The editor's top bar shows which source is in use.

**Real pressure on Wayland, Windows and macOS needs a GPUI patch.** GPUI would have to forward
`zwp_tablet_tool_v2` pressure and tilt (Wayland), `WM_POINTER` / `POINTER_PEN_INFO` (Windows)
or `NSEvent.pressure` and `tilt` for pen events (macOS).

**Status:** the X11 side channel is implemented and its decoding is unit-tested. Under
`xvfb-run`, `--example sketch -- <dir> --new` connects, queries XI 2 and selects events on
GPUI's window, then reports "no tablet found" and simulates pressure. It has not been tried
with a real tablet, because none was attached during development.
