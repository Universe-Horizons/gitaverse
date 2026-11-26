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
  A mirrored stroke is stored as a second stroke. Everything also works with a pen alone: see
  "Pen-only navigation" below.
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
| V / Z / R | Hand / zoom / rotate tool; the same key again goes back to the tool before |
| Space+drag / Shift+Space+drag | Pan / rotate |
| F or Ctrl+0, 1, 0 | Fit; 100 %; reset the rotation |
| Y | Symmetry ruler |
| Ctrl+Shift+N | New layer |
| PgUp / PgDn | Previous / next page |
| Home / End | First / last page |
| Ctrl+Enter | New page after the current one |
| Ctrl+Shift+P | Open or close the page overview |
| Ctrl+G / Ctrl+Shift+G | Group the selected layers / ungroup the selected group |
| Ctrl+E | Merge the active layer down |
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
- **Notebooks and pages** (`model::Notebook`, `view::pages`): each drawing is a notebook of
  pages of one canvas size and paper, turned like a notebook. The page bar under the canvas
  (outside the canvas element, so the canvas and the puck end above it) has the previous and
  next arrows, "Page n / N" (a tap types a page number, `RenameTarget::PageNumber`), Add page
  and the page overview button, as 36 px pen targets; PgUp, PgDn, Home and End turn pages too.
  Changing pages plays a page turn (`pages::TurnKind`): the old page's last frame slides aside
  over the canvas for 200 ms (left going forward, right going back) or, for a far jump, fades
  out in 140 ms. It is detected at render by the shown page's id (so a key, a button, adding,
  deleting or undoing all turn), is a picture with no hitbox (the canvas under it already shows
  the new page and takes the pen), and is off with `prefs` `"page_turn": false` (View menu) or
  GPUI's `reduce_motion`. The page overview (the bar's button, Ctrl+Shift+P) is a grid of
  cards over the canvas with a thumbnail per page (the current page from the layer cache
  500 ms after the last edit, or at once when the overview opens, the others with
  `export::thumbnail` on the background executor whenever their `Editor::page_revision` moves
  on) and open (tap), add, rename (double tap or pencil; Enter or a tap elsewhere keeps the
  name, Esc cancels), duplicate, move earlier/later (buttons, or drag a card onto another) and
  delete (confirmed) as 32 px buttons. Home and End always fade, even to the next page. The
  page spread (`view::spread`) draws up to two pages each side of the current one beside it,
  clipped to the room outside the page's box (never over it, with a 12 px gutter by its edge),
  dimmed and blurred, plus a + card after the last page; a tap turns there. Its pictures are
  `blur::box_blur_rgba8` of the page thumbnails on the background executor, kept by thumbnail
  revision for the pages within ±3 of the current one; Fit leaves side room for it, and
  `prefs` `"page_spread": false` (View menu) turns it off. One linear undo history covers every page (`history::Edit`); undoing
  an edit of another page shows that page. Each page remembers its active layer.
- **Layer thumbnails** (`view::layer_thumbs`): each layer and group row of the layers panel
  starts with a 32 × 24 picture (the page's shape, on its paper): a layer's strokes alone, or a
  group's layers composited with their own and inner groups' visibility and opacity; a hidden
  item's is dimmed. They are drawn with `export::render_flat` on the background executor 500 ms
  after an edit, like the page overview's, and kept by a content fingerprint of each item, so only
  the items whose strokes (or, for a group, whose layers' effects) changed are drawn again; the
  fingerprints are taken on a copy of the page in the background. When the rows move (another
  page, or layers added, deleted, moved or grouped, by an edit or undo), each row is pointed
  at its own picture at once and the missing ones are drawn without the delay.
  They are decorative and stay out of the accessibility tree.
- **Canvas size for new drawings** (`model::CanvasSize`, `CanvasPreset`): the gallery's "New
  drawing" opens a dialog with six presets, a custom width and height (16 to 8192 px per side),
  a swap button and the canvas memory the editor will use (five RGBA buffers). The last size is
  kept in `prefs` (`"canvas"`). The page strip's old `"pages"` flag is ignored when read.
- **Layer groups and lock** (`stack`, `view::panels`): groups nest up to four deep and are a
  flat model (each layer names its group, each group its parent; a group's layers are one
  contiguous run of the stack). The pure planners of `stack` build every operation as a
  `history::PageEdit` (group, ungroup, delete, duplicate, move up/down/in/out, merge down,
  flatten) and the editor applies it as one undo step. Selection is per page (Ctrl toggles,
  Shift selects a range of siblings); collapsed groups are session state. A locked layer
  refuses strokes, fills, merging and flattening.
- **Tool icons:** the tool rail's pencil, ink pen, marker, airbrush, eraser and paint bucket are
  SVG icons of the theme (`gitaverse_ui_theme::IconName::Brush*`, `PaintBucket`), drawn in the
  Material Symbols em box and weight; their accessible names are unchanged ("Pencil (P)", ...).

## Pen-only navigation and the pen's feel

For people who draw with only a pen (a Wacom or another tablet), with no keyboard or mouse at
hand. The maths is `navigation` (pure, unit-tested), the input handling `view::canvas`, the
puck `view::nav`, the Pen popover `view::pen`.

| With the pen | Does |
|---|---|
| **Hand** tool (rail, V) + drag | pans |
| **Zoom** tool (rail, Z) + tap | zooms in ×1.5 around the tap; with Alt, or "Tap zooms out" in the side panel, out |
| **Zoom** tool + drag | up or right zooms in, down or left out, continuously, around where the drag started (scrubby zoom: ×2 per 120 px) |
| Double-tap the zoom tool's rail button | fits the drawing to the screen |
| **Rotate** tool (rail, R) + drag | turns the canvas around the view centre; it rests on 0°, 90°, 180° and 270° (within 4°), Shift gives 15° steps |
| **Rotate** tool + tap, or the top bar's "0°" | resets the rotation |
| Press a navigation tool's rail button and drag on onto the canvas | uses that tool until the pen lifts, then the previous tool comes back (spring-loaded) |
| Tap a navigation tool again, or "Back to …" in the side panel | gives back the tool drawn with |
| **Puck** (bottom-right corner until moved): drag its centre | pans |
| Puck: drag the top or bottom of its ring up or down | zooms around the view centre |
| Puck: twist the left or right of its ring around its centre | rotates (snapping as the rotate tool) |
| Puck's **Fit** / **100%** buttons | fit; 100 % |
| Puck's **grip** (the handle above the right of its ring) + drag | moves the puck anywhere over the canvas, never past its 16 px margin |
| Double-tap the puck's grip, or View → "Puck back to the corner" | puts the puck back in the bottom-right corner |
| Lower barrel button (middle button) + drag, hovering or touching | pans |
| Upper barrel button (right button) + drag, hovering or touching | scrubby zoom around where it was pressed (it opens nothing) |
| Back / forward buttons (if the driver sends them) | undo / redo |
| Trackpad pinch | zooms around the gesture's centre |
| Two-finger scroll / Ctrl or ⌘ + scroll / mouse wheel / Shift + wheel | pan / zoom / zoom around the pointer / rotate |
| Tap with a brush (moves less than 2 px) | one round dot at the touch point, at the tap's strongest pressure |

A tap is told from a drag by distance alone (under 3 px for the navigation tools, 2 px for a
dot), not by time: GPUI's pointer events carry no timestamps, and a frame drawn between two
events must not turn a tap into a drag. A barrel button pressed while the tip draws keeps the
stroke so far and takes over; a drag ends when the button that started it is released. The
puck can be hidden from the top bar's **View** menu. Its grip is a 36 × 28 px target in its own
row above the ring, to the right of the ring's zoom mark, so a zoom or twist drag on the ring
never moves it. Where it sits is a `navigation::PuckPlace`: fractions (0 to 1) of the room the
puck has over the canvas, `(1, 1)` being the bottom-right corner. The view lays it out with
spacers that share that room in those fractions, so it stays inside the canvas on the very
frame the window or a panel changes the canvas's size. The page bar sits under the canvas, so
the puck is always clear of it. The top bar's zoom buttons, the zoom
percentage (a menu: Fit, 50 %, 100 %, 200 %), the rotation and its "0°" reset are 30 px pen
targets with tooltips.

**Pen pressure** (the top bar's **Pen** popover, `feel::PressureCurve`): a soft…firm slider (a
gamma from 1/3 to 3; linear in the middle) and a minimum width (0 to 90 % of full pressure),
applied to every pen sample before the brush maps it to width or opacity, with a live preview
of the curve and of a stroke from light to full pressure with the current brush.

**Per brush** (side panel; `editor::BrushSettings`):

- **Smoothing** 0–100 (`feel::Smoother`): 0 stores the pen's samples raw; up to 20 (the
  default) it is the one-euro filter against jitter, held within 0.75 view pixels of the pen
  (`feel::JITTER_LEASH`) so handwriting keeps its size and corners. Where the pen turns back
  (the tip of a u) the stroke is put on the turning point, and at a sharp corner the leash
  shortens; both are judged against the steadied stroke's heading and the pen's measured
  jitter, never a single raw step, so a shaky pen keeps its jitter filtered. Above 20 the
  stroke also follows the pen on a pulled string (a lazy brush, up to 16 view pixels at 100,
  `feel::MAX_STRING`) for steadier lines: it rounds corners by at most the string and never
  shrinks a shape. Distances are in view pixels whatever the zoom, and samples dispatched in a
  burst (0 s apart) are filtered as at least 4 ms apart. When the pen lifts, the stroke is
  finished to the pen's last point.
- **Pressure drives** size, opacity or both (`model::Dynamics`), and every stroke records the
  response it was drawn with (`model::Engine`). By default pressure drives both width and
  opacity on the pencil and the airbrush, and the width on the ink pen, the marker and the
  eraser (`Dynamics::default_for`). The marker's tone stays even: a wide brush whose opacity
  followed pressure showed its dabs as rings and wedges where it turned or crossed itself, so
  its pressure moves its width further instead (40 % to 100 %). New strokes use engine 2, which gives every brush a
  response you can see; strokes saved before it keep the classic response
  (`raster::BrushParams::radius` and `dab_alpha`). `p` is the pressure after the curve; a
  factor applies only when pressure drives that property:

  | Brush | Engine | Radius (share of half the size) | Coverage before the stroke opacity |
  |---|---|---|---|
  | Pencil | classic | 0.5 + 0.5p | 0.10 + 0.90·p^0.88 |
  | Pencil | 2 | 0.35 + 0.65p | through (0, 0.08), (0.1, 0.24), (0.35, 0.64), (0.6, 0.88), (1, 1) |
  | Ink pen | both | 0.15 + 0.85p | 0.08 + 0.92p |
  | Marker | classic | 0.8 + 0.2p | 0.08 + 0.92p |
  | Marker | 2 | 0.4 + 0.6p | 0.25 + 0.75p (when the user sets pressure to drive it) |
  | Airbrush | classic | 0.3 + 0.7p | 0.04 + 0.36p, spread over all overlapping dabs |
  | Airbrush | 2 | 0.6 + 0.4p | 0.08 + 0.32p, reached in one pass at the centre |
  | Eraser | both | 0.4 + 0.6p | 0.08 + 0.92p |

  Every brush but the airbrush keeps, per pixel, the strongest capsule of the stroke (see
  "Rendering and memory"), so a stroke does not darken where it crosses or retraces itself. The
  airbrush builds up. The ink pen and the eraser follow pressure in width only (the ink pen's
  tone is full from a light touch). Measured by the `handwriting` example's `brushes` case (straight lines at constant
  pressure, each brush at its defaults; width is ink per column over peak alpha; alpha includes
  the stroke opacity):

  | p | Pencil 3 px: width / centre darkness / ink per column | Marker 24 px, 80 %: width / alpha | Airbrush 80 px, 60 %: width / centre alpha |
  |---|---|---|---|
  | 0.1 | 1.5 px / 0.11 / 0.16 | 11.1 px / 0.80 | 20.2 px / 0.07 |
  | 0.2 | 1.6 px / 0.25 / 0.39 | 12.5 px / 0.80 | 21.4 px / 0.09 |
  | 0.35 | 1.8 px / 0.56 / 0.99 | 14.7 px / 0.80 | 23.7 px / 0.11 |
  | 0.6 | 2.2 px / 0.83 / 1.85 | 18.3 px / 0.80 | 27.3 px / 0.16 |
  | 1.0 | 3.0 px / 1.00 / 3.01 | 24.1 px / 0.80 | 33.2 px / 0.23 |

  The pencil's paper grain is a texture fixed to the canvas (`grain`, the same at every scale):
  a pixel keeps `0.3 + 0.7·smoothstep(t − 0.4, t + 0.4, grain)` of the coverage
  (`grain::FLOOR`, `grain::SOFTNESS`), the threshold `t` chosen so the share of the paper
  marked follows the engine's table. A pit only lightens the line: it never cuts a hole through
  a thin one, which zoomed in read as white beads. Engine 2 marks 45 % of the paper at the
  lightest touch, 88 % at a writing grip of 0.35, 94 % at 0.6 (some tooth stays at a firm
  press) and all of it at full pressure; the classic table is the share the first pencil's
  per-pixel grain marked (baked), so old pencil strokes keep their tone: their ink per column
  is within 5 % of what it was at every pressure. Pressure that drives only the size draws at
  full darkness without grain. A light touch can be lifted with the pen popover's softer curve;
  the brush itself bakes in no softening.
- **Tilt shading** (off by default for every brush; `raster::TILT_FROM`): only a pen leaning
  past 0.75 (0 upright, 1 flat) shades, eased in: the dab broadens up to 1.3 times, lightens up
  to 15 %, and softens its edge only when the pen is nearly flat. A writing grip (a lean of 0.5
  to 0.7) renders exactly as without tilt. This is decided when a stroke is drawn, not stored,
  so pencil strokes saved with `+tilt` under the older, much stronger response (2.5 times
  broader, 60 % lighter, soft) render with the new one.
- **Tapered ends** (the ink pen's default, `feel::taper`): each end thins over about one
  diameter (at least 3 px), at most 30 % of the stroke's length, down to 35 % of the pressure at
  the tip; where the two ends meet the thinner wins, so a short stroke keeps its body. The
  shares are applied once the stroke's length is known: the stored pressure includes them.

These, with the pressure curve, whether the puck shows and where it sits (`puck_at`: `x` and
`y` from 0 to 1; missing or out of range, the corner), are the settings that follow the
user (`prefs::Prefs`): kept in the app settings as `ui.imagination` (validated by
`gitaverse-app-settings`) through the view model's `ImaginationPrefs` contract
(`BridgeImaginationPrefs` over the window's `GitBridge`, or `MemoryImaginationPrefs` without a
core), saved 400 ms after the last change and when the view goes away, and restored in every
drawing and tab. They carry `"brush_rev": 3` (`prefs::BRUSH_REV`). Presets saved before revision 2 have their pencil brought to the current defaults once (opacity exactly 0.9 becomes 1, tilt shading on becomes off); presets saved before revision 3 have the marker's opacity exactly 0.5 become 0.8 while its `"pressure"` is still `"size"`, and the airbrush's `"pressure": "opacity"` become `"both"` (`prefs::migrate_rev3`). Any other value, and any value the user chose, stays; the pressure curve is never migrated. Switching brushes restores each brush's own settings.

**Hover outline:** over the canvas the brush's outline shows at its real size for the zoom
(full pressure while hovering, the stroke's pressure while drawing), with a crosshair when it
is under 8 px. GPUI 0.3.9 has no hidden cursor style, so the system cursor stays a thin
crosshair over the canvas (an open or closed hand while panning) and is the arrow on the
panels.

**Barrel buttons by platform.** GPUI maps X11 buttons 2, 3, 8 and 9 to middle, right, back and
forward, and macOS button numbers 1, 2, 3 and 4 the same way (`RightMouseDown`,
`OtherMouseDown`), so the barrel buttons arrive as ordinary GPUI mouse buttons on both; the
macOS `NSEvent` monitor is not involved and was not changed. xf86-input-wacom sends the lower
barrel button as button 2 and the upper as 3 by default; on macOS the Wacom driver sends what
its control panel says (often right click and middle click, or a modifier). A button the driver
maps to a key or a modifier never reaches the canvas as a button. On macOS a Ctrl+click
arrives as a right button (GPUI), so it zooms too.

**A stroke is never dropped by the view.** `ImaginationView::save` (the autosave, Ctrl+S, the save queued behind a running one) returns while `Editor::is_drawing` and re-arms the autosave; `leave_editor` and `flush` (tab closed, app quit) end a stroke in progress instead of cancelling it, and `leave_editor` writes the edits made after a save that is still running once that save ends (the drawing is gone from the view by then). While the tip is down, `ImaginationView::run` ignores Undo and Redo and finishes the stroke before page, layer, group, merge, page-overview and History commands; the canvas ignores Back and Forward, ends an unfinished stroke before a new tip press, and ends a `Drag::Draw` whose stroke the editor no longer has. Escape is the one way to cancel a stroke.

**Latency** (`examples/latency.rs`): see "Rendering and memory".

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
- **Example** (version 2; the full one is in `src/format.rs`):

  ```json
  {
    "format": "gitaverse-imagination-drawing",
    "version": 2,
    "width": 2560,
    "height": 1600,
    "background": "#ffffff",
    "pages": [
      {"id": "p1", "name": "Page 1"},
      {"id": "p3", "name": "Cover"}
    ],
    "groups": [
      {"page": "p1", "id": "g1", "name": "Sky", "visible": true, "opacity": 1}
    ],
    "layers": [
      {
        "page": "p1",
        "name": "Moon",
        "group": "g1",
        "visible": true,
        "opacity": 1,
        "locked": true,
        "strokes": [
          {"brush": "ink", "color": "#1d1d1f", "size": 8, "opacity": 1, "points": [[10.5, 20, 0.42]]}
        ]
      },
      {
        "page": "p3",
        "name": "Layer 1",
        "visible": true,
        "opacity": 1,
        "strokes": []
      }
    ]
  }
  ```

  Key orders: a page line is `id, name`; a group line `page, id, name, [parent,] visible,
  opacity`; a layer `page, name, [group,] visible, opacity, [locked,] strokes`. Optional keys
  are left out when they hold their default. A new page or group id is the largest one + 1
  (so deleting the highest page and adding one reuses its id).
- **`drawing.json` fields:** each drawing is a notebook of pages, all in one file:
  `format` (`"gitaverse-imagination-drawing"`), `version` (2), `width`, `height`, `background`
  (`#rrggbb`, shared by every page), `pages` (one line per page, `{"id": "p1", "name": "Page 1"}`,
  in the user's order), `groups` (one line per layer group, left out when there is none) and a
  flat `layers` array. Each layer names its `page` and has `name`, an optional `group`,
  `visible`, `opacity`, an optional `locked` and `strokes`; a group names its `page`, `id`, an
  optional `parent`, `visible` and `opacity`. Groups and layers are written page by page in
  ascending page id order (so reordering pages changes only the `pages` lines), layers bottom
  first: their order is the stacking order. Page ids (`p<n>`) are unique in the file, group ids
  (`g<n>`) unique within their page. Each stroke has `brush`
  (`pencil|ink|marker|airbrush|eraser`), `color`, `size` (the diameter at full pressure),
  `opacity` and `points`. The full example is in `src/format.rs`.
- **Migration from version 1:** a version 1 file (no `pages`, no `page` keys) reads as a
  one-page notebook (`p1`, "Page 1", no groups, nothing locked). Saving writes version 2; the
  git diff of that first save is the `version` line, the added `pages` block and one
  `"page": "p1",` line per layer, and the stroke lines do not change. A build that only knows
  version 1 refuses a version 2 file (`UnsupportedVersion(2)`) and never saves over it. Old
  revisions still open in the history, compare and restore, since every reader goes through
  `format::from_json`. `idea.json` keeps version 1.
- **Points:** each point is `[x, y, pressure]`, or `[x, y, pressure, tilt_x, tilt_y]` with tilt
  from -1 to 1. The pressure is stored after the pressure curve and the ink pen's taper, so
  what is stored is what was drawn. How a stored stroke looks (the brushes' response to
  pressure and tilt, the curve through the points) is decided when it is rendered, so files do
  not change when it improves, and older strokes render with the current response.
- **Dynamics:** a stroke may have `"dynamics"` after `opacity`: what pressure drove (`size`,
  `opacity` or `both`) and `+tilt` when tilt shaded it, for example `"dynamics": "both+tilt"`.
  It is written only when it differs from the brush's classic response (pencil `both`,
  airbrush `opacity`, ink, marker and eraser `size`, no tilt), so files written before it read
  and render exactly as before and a stroke has one form. It did not bump `version` (1 at the
  time; pages and groups made it 2): an older build
  ignores the key (an unknown key of the same version) and draws such a stroke with the classic
  response, and drops the key if it saves the file; the points are kept. An unknown value is
  refused.
- **Engine:** a stroke drawn since engine 2 has `"engine": 2` after `dynamics` (or after
  `opacity` when it has none), for example `"dynamics": "both", "engine": 2`: the pressure
  response it was drawn with (see "Pressure drives"). A stroke without the key has the classic
  response, so files written before it read and render as before, with the cleaner edges and
  grain. It did not bump `version`: an older build ignores the key and draws such a stroke with
  the classic response, and drops the key if it saves the file; the points are kept. An engine
  this build does not know refuses the file (`FormatError::Invalid`), so it is never saved over.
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

Strokes are rasterized with tiny-skia pixmaps. Each stroke's position is a centripetal
Catmull-Rom curve through its samples (`smoothing::catmull_rom_centripetal`, which neither
bulges nor loops where samples are unevenly spaced, as a fast stroke at 60 Hz), walked in steps
proportional to the brush radius, with a dab at each step. Pressure and tilt are interpolated
linearly between samples and clamped, so they never overshoot. The dab's radius and alpha come
from the pressure. A stroke's dabs go into a scratch buffer the size of its bounds, composited
with the stroke opacity (`destination-out` for the eraser), in one of two ways:

- **Capsules, strongest wins** (pencil, ink, marker, eraser): every dab after the first is swept
  from the one before it, a capsule whose radius, alpha, edge softness and grain threshold go
  linearly from one end to the other, so curves keep a smooth outline instead of a chain of
  scallops (a marker of radius 30 on a ring of radius 80: the outer edge varies by 0.30 canvas
  px, 0.70 before). Each pixel keeps the strongest alpha any capsule gave it (the scratch holds
  alpha only until `raster::colorize`). Overlaps within a stroke do not darken, a single dab
  reaches the full coverage of its pressure (dots and taps are as dark as lines), and the
  stroke opacity applies to the whole stroke. Separate strokes build up over each other.
  (Keeping the capsule a pixel lies deepest in instead was tried: where opacity followed
  pressure it left hard seams at crossings and wedges in tight turns.)
- **Built up** (airbrush): soft round dabs are blended one at a time, so slow or repeated
  passes deepen. Each blend rounds to 8 bits with a dithered offset from an integer hash of the
  pixel and the dab (`raster::dither`): rounding a faint dab's edge the same way everywhere
  stacked into a visible pattern along the stroke.

Both combine dabs in an order-independent way, and the walker carries the previous dab across
segments (`raster::Walker`), so the live stroke, drawn a segment at a time, has the pixels of
the committed one.

**Paper grain** (`grain`). The pencil's grain is a 256 × 256 texture, one texel per canvas
pixel, repeating over the canvas: an integer hash per texel (0.3) mixed with value noise on a
lattice of 2 texels (0.7), rank-normalized so its values spread evenly over 0 to 1. Every render
samples it bilinearly at canvas coordinates: the canvas, the live stroke, 2× exports (whose
grain used to be twice as fine), thumbnails and the screen-resolution tiles all show the same
paper. Thresholds per pressure are found at start-up by bisection so the share of paper marked
follows each engine's table; between texels (any scale but 1) a second table keeps that share.
Below half scale (thumbnails) the grain is drawn as its mean.

**Detail view** (`detail`, used by `viewport`). Zoomed in past one device pixel per canvas
pixel (above 50 % on a Retina screen, above 100 % elsewhere), the canvas is drawn from the vectors at screen
resolution instead of magnifying the layer cache. The view keeps three sets of 256 × 256 tiles
(the paper and the layers below the active one, the active layer, the layers above) at a scale
`s`, the smallest √2^k (√2 to 64) at or above the device zoom, each with a 2-pixel apron. A
tile is drawn into the frame as its own rectangle through a bilinear pattern without
anti-aliasing, so every device pixel belongs to one tile and no seam shows at any rotation.
Tiles follow the layer cache's signals (`LayerCache::outer_revision` for below and above,
`LayerCache::layer_epoch` for the active layer; strokes added to the active layer are drawn
into its tiles), and tiles more than one tile away from the view are dropped. A stroke's dabs
are placed once at the tiles' scale, and each tile draws only the runs of them whose capsules
reach it (`raster::render_dab_runs`), so a long stroke costs its own pixels, not its length
times the tiles. While a stroke is drawn, the cache holds what lifting the pen would commit
(`LayerCache::live_strokes`, built by the same code as `Editor::end_stroke`, and only while the
last frame drew from it, `LayerCache::wants_live_strokes`; a frame that finds none yet shows
the layer cache's display instead); the tiles it touches are shown with it composited in,
each keeping the dabs that stopped changing in a scratch of its own, so a frame draws only the
newest ones. Its dabs are walked again each frame only from two segments before the first point
that changed. When the pen lifts, those scratches become the stroke's marks in the active
tiles, so the commit draws only the last dabs and lifting the pen changes no pixel. The tiles
of a frame are capped at 160 MiB, the scratches of the stroke being drawn included (a tile
with no room left for one draws the stroke's dabs again each frame); past that a lower step is
used, and below √2 the layer cache is shown. Below one device pixel
per canvas pixel, or with `GITAVERSE_IMAGINATION_DETAIL=0`, the layer cache's buffers are
drawn with bilinear filtering, nearest-neighbour only from 8 device pixels per canvas pixel.
On screen at 180 % on a Retina display (`handwriting` example, `edges` case), a size-16 ink
line's edge goes from 10 % to 90 % in 1.60 device pixels (3.43 before; 1.33 for the same line
rendered straight at device resolution) and wobbles by 0.26 device pixels (3.85 before), and
the marker ring's outer edge by 0.54 device pixels (1.50 before).

Input is smoothed with a one-euro filter and, at higher smoothing, a lag (see "Pen-only
navigation and the pen's feel").

**Layer cache** (`cache.rs`). Memory does not depend on the number of layers. The cache holds:

- `below`: the paper and every layer under the active one, composited;
- `layer`: the active layer alone;
- `above`: every layer over the active one;
- while drawing, a `display` buffer and a `live` scratch buffer (the stroke's final segments).
  The newest part of the stroke, whose curve and end taper the next sample can still change,
  is a small provisional tail (`raster::LiveTail`, the size of its own bounds) merged over
  `live` into `display` and replaced at every sample. It is drawn as the stroke would be
  committed if the pen lifted now (finished at the pen's raw position, with its end taper, or
  as a tap's dot), so the stroke reaches the pen and lifting it changes no pixel.

That is at most 5 canvas buffers, whether the drawing has 1 layer or 100, however deep its groups
nest and however many pages it has: the cache holds the current page only, and switching pages
rebuilds it. A group's visibility and opacity are applied to each of its layers
(`Drawing::layer_effect`: visible when the layer and every enclosing group are visible, opacity
the product of theirs), so a group never needs a buffer of its own; the price is that two
overlapping layers of a translucent group show through each other. Renaming or locking
(`history::Touched::Meta`) rebuilds nothing. Page thumbnails in the strip fit 112 × 84 (drawn
at 2×) and are drawn small from the vectors, so they cost no canvas buffer; so are the layers panel's
thumbnails (64 × 48 at most, one image per distinct content). A new stroke is drawn
straight onto `layer`. Hiding a lower layer rebuilds only `below`. The live stroke is drawn
incrementally, and only the changed rectangle of `display` is recomposited. The viewport keeps
the layers under and over the active one at view resolution, so a frame during a stroke costs
one transformed draw of the active layer.

**Live stroke latency.** The live stroke is drawn incrementally end to end: the editor draws
the new segment's dabs into the `live` buffer and recomposites only that rectangle of
`display`; the layer cache records the rectangles (`LayerCache::damage_since`); the viewport
then composites only their device rectangle into the frame (`Viewport::render` keeps what the
frame shows and redraws it whole only when the view, the outer layers or the active layer's
opacity changed); and `Viewport::image` converts only those rows to GPUI's BGRA. Measured with
`examples/latency.rs` (a 2560 × 1600 canvas with three layers, a 1600 × 1000 view, a wavy
stroke of 400 pen samples, this crate and tiny-skia at opt-level 3:
`cargo run -p gitaverse-ui-imagination --example latency --config
'profile.dev.package.gitaverse-ui-imagination.opt-level=3' --config
'profile.dev.package.tiny-skia.opt-level=3'`), per pen sample, from the sample to the image
GPUI paints:

| Brush | Before (whole frame) p50 / p95 | Incremental p50 / p95 | With the provisional tail p50 / p95 |
|---|---|---|---|
| Ink pen | 29.8 / 38.7 ms | 0.28 / 0.51 ms | 0.45 / 0.73 ms |
| Pencil | 29.1 / 34.3 ms | 0.23 / 0.25 ms | 0.47 / 0.81 ms |
| Marker | 28.3 / 30.0 ms | 0.26 / 0.35 ms | 0.41 / 2.19 ms |
| Airbrush | 30.6 / 39.0 ms | 0.49 / 0.54 ms | 1.41 / 1.79 ms |

The last column redraws the stroke's provisional tail at every sample (the editor's part is
0.03 to 0.08 ms, 0.8 ms for the airbrush's large soft dabs). On the same machine and day the
code before the tail measured 0.43 / 0.68, 0.42 / 1.93, 0.35 / 0.62 and 0.71 / 1.51 ms, so the
middle column's numbers are from a faster run.

A frame drawn whole (the view moved) still costs about 28 ms, 60–70 ms with a fresh viewport
whose view-resolution buffers are built too, plus 2.5–4 ms for a whole image. GPUI's texture
upload of the 6 MiB frame and the display's refresh come on top and are not measured.

With capsules, the grain texture and the live strokes for the detail view, the same run
measured per-sample totals p95 of 0.38, 0.40, 0.44 and 1.18 ms (ink pen, pencil, marker,
airbrush; 0.45, 0.46, 0.53 and 1.40 ms before on the same day). The example also draws on a
Retina window at 180 % (1512 × 982 logical pixels at scale 2, a 3024 × 1964 frame, every layer
from detail tiles): frame and image p95 4.39, 4.16, 6.34 and 10.89 ms (7.28, 4.60, 7.66 and
11.25 ms before, magnifying the layer cache); a fresh viewport there renders every visible tile
(195 to 525 ms, the airbrush's large soft dabs the slowest). A 30 s hatching stroke at 200 Hz
(about 24,000 canvas pixels) at Retina 180 % keeps its frames at 3–4.5 ms (pencil, ink pen,
marker) and 10 ms (airbrush) from its first second to its last, and the frame after the pen
lifts takes 0.17–0.21 s; a fresh frame with that stroke in view takes 0.5–0.6 s (pencil, ink
pen), 1.3 s (marker) and 9.5 s (airbrush, whose soft dabs at 4 pixels per canvas pixel cover
16 times the pixels they cover at canvas resolution). Rendering the memory test's
drawing (below) at canvas resolution takes 1.18 times as long as with the dabs and per-pixel
grain of before (1.73 s against 1.47 s, opt-level 3).

**Measured** with `cargo test -p gitaverse-ui-imagination --test memory -- --nocapture`. The
drawing is 2560×1600 with 10 layers, 2,000 strokes (about 109,000 points) and a mix of all
brushes. The test builds the cache, draws a live stroke, composites a 1600×1000 frame and a
Retina frame at 180 % (3024 × 1964) from detail tiles, and renders the thumbnail.

| What | Size |
|---|---|
| Layer cache | 78 MiB (5 × 15.6 MiB) |
| Viewport buffers | 18 MiB |
| Frame image handed to GPUI | 6 MiB |
| `drawing.json` | 2.8 MiB |
| `preview.png` | 356 KiB |
| Detail tiles of the Retina frame | 85 MiB (at most 160 MiB) |
| **Peak RSS of the test process (VmHWM)** | **≈277 MiB**, from a 3.7 MiB baseline (≈106 MB without the Retina frame) |

The Retina frame's tiles take 1.3 times as long as the cache's build in the same (unoptimized)
test build.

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

### Diagnostics

The **Pen** popover (`view::pen`) shows whether the pressure reaches the brush, so a broken
pipeline can be told from a brush or a setting:

- **Status and live reading:** the source (`macOS tablet, pen tip`, `XInput2 <device>, range
  0..65535`, or `Wayland session: pen pressure needs an X11 session`), the newest raw pressure
  and what it is after the curve (`pressure 0.42 → 0.42 after curve`, or `no pen sample`), and
  a count of plain mouse events that arrived while the pen was near.
- **Test strip** (220 × 40 px, `pen-test-strip`): press on it to see two bars (raw and after the
  curve) and the peak of the press (`pen-test-peak`). It polls every frame while pressed, since a
  pen held still on macOS sends pressure changes only.
- **Last stroke** (`pen-last-stroke`, `view::pen::last_stroke_text`): `Last stroke: 142 events in 0.71 s (200 a second): 138 pen, 4 filled, 0 simulated; pressure 0.08–0.86 before the curve` (`pressure::diag::StrokeStats`, reset by `PenInput::begin_stroke`, timed by the events' own clock: `StrokeStats::duration`, and `rate` while the pen moved, pauses over 50 ms left out), with a sparkline of the stroke's pressures (`pen-last-stroke-sparkline`; dots mark filled and simulated values). The status line ends with the source's event tally (`SourceDiag::event_tally`, for example `events seen: 1520 pen, 3 mouse, 2 proximity`; on macOS `for other windows` counts tablet samples whose window number is not the view's, `TabletEvent::OtherWindow`). `view::pen::pressure_hint(stats, tablet_seen, curve)` shows the first hint that applies, the first three only for a stroke begun with a pen near (`StrokeStats::pen_near`; on X11, with a tablet plugged in): no pressure (every event of the stroke simulated after a pen was seen in this session, `PressureSource::tablet_seen`); "Pressure barely changed. Check the Wacom driver and its Tip Feel" (a simulated event or a range under 0.15); few events (under 100 a second over at least 0.25 s and 20 events); a minimum width of 25 % or more. That line is the decisive check: it tells a pen that sends no pressure, or too few events, from a brush response or a stale setting.
- **`GITAVERSE_PEN_TRACE=<file.csv>`** (`pen_trace`): one row per tablet event (the macOS monitor
  or the X11 channel, source `monitor`) and per pointer event of a stroke (`gpui`), with columns
  `t,source,type,subtype,x,y,scale,pressure,matched,used` (`matched` is `hit`, `nearest` or
  `miss`). `cargo run -p gitaverse-ui-imagination --example pen_replay -- <trace.csv> <outdir>`
  feeds a trace through `PenInput` and the editor and writes the pencil strokes as a PNG with each
  stroke's counts (`-- --synthetic <outdir>` replays a built-in trace).

Pipeline behaviour these rely on: a press that matched a hovering sample (pressure 0) is unknown
and the first sample with pressure within `FIRST_CONTACT_EVENTS` (4) events or
`FIRST_CONTACT_TIME` (40 ms) raises the first points; an event without a sample keeps the held
pressure (no extrapolation); an event at the same position as the one before takes the newest
sample (`SampleQueue::take`); pressing harder in place raises the first point; a pen-up at
pressure 0 keeps the held pressure; on macOS a plain mouse event within `PEN_MOUSE_GRACE`
(250 ms) of a tablet sample, or during a stroke, is only counted, so the pen is not dropped to
simulation; the X11 axis atoms are interned without `only_if_exists`, so a tablet plugged in
after start-up is found.

### Check your Wacom

1. **Driver:** the Wacom driver (on macOS, Wacom Center) is installed and lists the tablet.
   Without it `NSEvent` pressure is only 0 or 1.
2. **Tip Feel:** the driver's curve is applied before Gitaverse reads the pen, and Gitaverse's
   own curve stacks on it. Put Tip Feel at its middle (the default) and the Pen popover's curve
   at Linear with a minimum width of 0 (Reset). On X11, `xsetwacom get "<stylus>" PressureCurve`
   should print `0 0 100 100` and `echo $XDG_SESSION_TYPE` should print `x11`.
3. **Readout:** the status names the tablet; on the test strip a light press reads about
   0.05–0.15 and a firm one reaches 0.9–1.0 with the pen held still.
4. **Last stroke:** after writing a word it shows 0 simulated, a few filled at most, a range wider than 0.3 and at least 120 events a second.
5. **Otherwise:** run with `GITAVERSE_PEN_TRACE=~/pen.csv`, draw three strokes and keep the CSV.

### Manual pen-only navigation test (macOS or Linux X11, a Wacom pen, no keyboard or mouse)

Open a drawing, put the keyboard and mouse away.

1. **Rail.** The rail shows a hand, a magnifier and a turning arrow under the eyedropper; the
   active tool is highlighted. Tap the hand and drag on the canvas: the canvas moves, nothing is
   drawn. Tap the hand again: the brush you had comes back. The side panel's "Back to …" does
   the same.
2. **Zoom tool.** Tap it, then tap the canvas: it zooms in around the pen tip. Turn on "Tap
   zooms out" in the side panel and tap: it zooms out. Drag up or right: it zooms in smoothly
   around where you started. Double-tap the tool's button: the drawing fits the screen.
3. **Rotate tool.** Drag around the middle of the canvas: it turns and rests on 0°, 90°, 180°,
   270° when close. Tap: back to 0°. The top bar's "0°" does the same.
4. **Spring-loaded.** With the ink pen chosen, press the hand's rail button and, without
   lifting, drag onto the canvas: it pans; lift: the ink pen is back.
5. **Puck.** In the canvas's bottom-right corner: drag its centre (pans), the top or bottom of
   its ring up and down (zooms), its left or right side around the centre (rotates). Fit and
   100% under it work. Drag the small grip above the right of its ring: the puck follows the
   pen and stops at the canvas's edges, above the page bar; resize the window: it stays
   inside the canvas. Restart the app: it is where you left it. Double-tap the grip: back in
   the corner. View → Navigation puck hides it; restart the app: still hidden.
6. **Barrel buttons.** Hovering, hold the lower button and move: pans. Hold the upper button
   and move up or down: zooms (no menu opens). Now draw and press a barrel button mid-stroke:
   the stroke so far stays and the canvas pans or zooms. Report what each button does if
   different: on macOS the Wacom control panel decides what they send.
7. **Taps.** With the pencil, tap the canvas: a round dot. With a navigation tool, tap: never a
   dot.
8. **Pressure curve.** Top bar → Pen. Move Soft … firm to soft: the preview stroke gets wider at
   light pressure; light strokes on the tablet are wider and darker. Set a minimum width: the
   thinnest parts of a stroke stay at that width. Restart: the curve is kept.
9. **Smoothing and dynamics.** Smoothing 0: a quick wobbly line keeps its wobble. 80: the line
   trails behind the pen and is steady, and still ends under the pen when you lift. Pencil
   with Tilt shading: lean the pen: the stroke broadens and softens. Ink pen: strokes start and
   end thin. Marker with Pressure drives Opacity: crossing the stroke over itself does not
   darken it.
10. **Hover outline.** Hover over the canvas: a circle the size of the brush at this zoom
    follows the pen (a crosshair when it is tiny); zooming changes its size.
11. **Trackpad (macOS).** Pinch zooms around the fingers, two fingers pan, ⌘ + scroll zooms.
12. **Presets.** Set the pencil to size 10, smoothing 60, pressure drives opacity; choose the
    marker, then the pencil: its settings come back, also in another drawing and after a
    restart.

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
