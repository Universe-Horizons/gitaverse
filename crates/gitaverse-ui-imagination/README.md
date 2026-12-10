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
- **Gallery:** thumbnails (each drawing's `preview.png`: its first page as the canvas shows it,
  shrunk by area averaging, see "Storage format"); create, open, rename, delete and move
  drawings between ideas (one level of folders). Each card says how many commits changed the drawing and shows an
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
  cards over the canvas with a thumbnail per page (the current page from the layer cache,
  area-averaged as `preview.png` is (4 to 8 ms on the foreground for a 2560 × 1600 or A4
  page, under 1 ms when it was drawn through a bilinear filter, and dotted), at once when the
  overview opens and, while it is open, 500 ms after the last edit; with the overview closed
  nothing shows that card (the spread shows the other pages), so an edit does not draw it, and
  after a page turn it is drawn with the other pages; the others with `export::thumbnail` on the background executor whenever their
  `Editor::page_revision` moves on; drawn from the vectors, their lines thinner than 0.7 card
  pixels are drawn that wide, so a page's thin lines look darker on its card than on the
  current page's) and open (tap), add, rename (double tap or pencil; Enter or a tap elsewhere keeps the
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
gamma from 1/3 to 3; linear in the middle), a minimum width (0 to 90 % of full pressure) and a
top, the pen pressure that counts as full pressure (30 % to 100 % of the pen's range; 100 %
unless a fit lowered it). A pen sample's pressure `p` becomes
`min + (1 − min) · min(p / top, 1)^gamma` before the brush maps it to width or opacity. With a
top of 1 that is the curve as it was before it had a top, to the bit (a unit test compares
every level of a 16-bit pen), and the linear curve gives every pressure back as it came. The
popover shows a live preview of the curve and of a stroke from light to full pressure with the
current brush.

**Fit to my hand** (the popover's button; `feel::PressureCurve::fitted` over
`feel::HandPressures`) sets the curve from how the hand pressed in this session.

- **What is measured.** While strokes are drawn, `pressure::PenInput` keeps each stroke's pen
  pressures before the curve: only what a tablet sample gave with pressure, never a value
  simulated from speed (a mouse, a trackpad), held through a missed sample or without pressure
  (a hovering press, the pen-up). When the stroke ends, its body is counted: the samples
  strictly between 15 % and 85 % of the way from the first to the last (`HAND_BODY_MARGIN`; a
  pen sends its samples at an even rate, so that is the middle 70 % of the stroke's time), for
  strokes of at least 20 such samples (`HAND_STROKE_MIN`; a stroke counts its first 120,000,
  `pressure::HAND_STROKE_CAP`). The counts are a histogram of 1,001 levels, steps of 0.001
  (`HandPressures`). It lasts as long as the view's pen input, so over every drawing opened in
  the tab; it lives in memory only and is never saved (`PenInput::hand`).
- **Which strokes count.** Those that show how the hand presses to draw: drawn with the pen's
  tip and a brush that leaves a mark (pencil, ink pen, marker, airbrush), and kept. A stroke
  of the eraser does not count (the view names the brush, `PenInput::begin_brush_stroke`): a
  hand presses differently to rub something out, and the fit's top is a 99.5th percentile,
  which a second of firm erasing would move. Nor does any stroke begun while the pen's eraser
  end is the one near the tablet, whatever the brush: that end is another sensor than the
  tip (`PressureSource::eraser_end`, which only the macOS source answers: on X11 the pen's
  two ends are not told apart, so there only the eraser tool is left out). Nor does a stroke
  that is not in the drawing: one cancelled with Escape, or refused by
  a hidden or locked layer (`PenInput::cancel_stroke`). A stroke that is undone afterwards
  stays counted: it was still how the hand pressed.
- **The button** sits beside Reset at the popover's foot. It is greyed until 300 pressures
  are counted (`FIT_MIN_SAMPLES`: about two seconds of pen-down drawing at 200 samples a
  second), and the line above it, which is also the greyed button's tooltip, says where it
  stands (`view::fit_text`): `Draw a few words with the pen first.`, `Draw a few words more:
  120 of 300 pen samples so far.`, `Ready: 328 pen samples of this session.`, and `Fitted to
  328 pen samples of this session.` while the curve in use is the one they fit.
- **The foot stays in sight.** The popover is as high as what it holds and never higher than
  the canvas less its 8 px margin. In a lower canvas (in the app's smallest window,
  960 × 600, the canvas is 474 px high, and 512 px for the view alone; the popover wants
  about 600 px, and about 690 px with the hint and the line about full pressure) its body,
  from the preview to the hint, scrolls in the theme's scroll area (`pen-popover-scroll`)
  between the
  title and the foot (`pen-popover-foot`: a rule, the line about the hand, "Fit to my hand"
  and Reset), so the two actions are never cut off. The wheel and two fingers scroll the
  body; a pen drags the scrollbar's thumb, along the body's right edge, where the scrollbar
  shows when the pen hovers there. GPUI Kit follows the system in that
  (`Theme::sync_scrollbar_appearance`): on macOS with overlay scroll bars ("show scroll bars
  when scrolling") the thumb shows, and can be grabbed, only while something scrolls, so
  there a pen alone cannot scroll the body, as in the side panel and every other scroll
  area of the app. The body's scroll area keeps its
  content's height as its least height (`min_h_auto`): with the theme's zero minimum it
  counts as empty while the popover's own height is worked out (taffy resolves a
  percentage height against a zero minimum), and the popover collapses to its title and
  foot.
- **The fit.** The top is the 99.5th percentile of the counted pressures (`FIT_TOP_QUANTILE`:
  the firmest half percent, a slip or a blob, does not count) plus 0.03 (`FIT_TOP_HEADROOM`),
  kept within 0.3 to 1 and rounded to three decimals; from 0.97 up it is 1 (`FIT_TOP_SNAP`), so
  a hand that reaches the top of the pen's range keeps the whole range. The gamma is
  `ln ½ / ln(median / top)`, which draws the hand's median pressure at half, kept within the
  slider's 1/3 to 3 (a hand that presses at one pressure gets the firm end). The minimum
  width stays what it was. Firmness and top are rounded to the three decimals the settings
  keep, so the curve fitted is the curve that comes back after a restart. The quantiles are
  linear between ranks, as the scorecard's.
- **Afterwards** the sliders and the preview show the curve. Each slider moves its own part
  and leaves the top where the fit put it. While the top is below 1 a line under the sliders
  names it (`view::top_text`: `Full pressure at 63% of the pen's range`). **Reset** restores
  the linear curve over the pen's whole range. The histogram is not reset by a fit: fitting
  twice in a row gives the same curve.

On the sheet of "Stroke scorecard" (4,347 body pressures, median 0.706, reaching full
pressure) the fit is a top of 1 and a firmness of 0.813, a gamma of 1.99; a hand that draws
between 0.2 and 0.6 gets a top of 0.628 and a gamma of 1.54.

**Per brush** (side panel; `editor::BrushSettings`):

- **Smoothing** 0–100 (`feel::Smoother`, `steady`): 0 stores the pen's samples raw. Above 0
  the stroke is steadied in steps, each bounded in distance, so it keeps the shape the pen
  drew. Distances are in view pixels whatever the zoom.

  1. **The jitter filter** follows the pen sample by sample: the one-euro filter, held within
     0.75 view pixels of the pen (`feel::JITTER_LEASH`; less below a smoothing of 20) so
     handwriting keeps its size and corners. Where the pen turns back (the tip of a u) the
     stroke is put on the turning point, and at a sharp corner the leash shortens; both are
     judged against the steadied stroke's heading and the pen's measured jitter, never a
     single raw step, so a shaky pen keeps its jitter filtered. Samples dispatched in a burst
     (0 s apart) are filtered as at least 4 ms apart. When the pen lifts, the stroke is
     finished to the pen's last point.
  2. **The pulled string**, above a smoothing of 20 (`feel::Smoother::string`): the stroke
     follows what the jitter filter gives on a string (a lazy brush) of
     `16 · ((a − 0.2) / 0.8)^1.5` view pixels at a smoothing `a` from 0 to 1 (5.7 px at 60,
     16 px at 100, `feel::MAX_STRING`). It stays put until the pen is farther than the
     string from it, then trails it at that distance: calm lines that lag behind the pen,
     corners rounded by at most the string, and shapes of about the string's size made
     smaller (a 100 px circle keeps its radius; of the sheet's letters the smallest side of
     a bounding box keeps 0.52 of its length at 60 and 0.21 at 100). What the filter and
     the string give, less the samples the minimum point distance leaves out, are the
     stroke's *raw points*.
  3. **The averaging stabilizer** (`steady`; every brush's default) steadies the raw points
     along the stroke, looking both ways. A filter that only looks back trails the pen: its
     lag cuts corners and shrinks small writing. The tremor a slow hand leaves is a few
     pixels long along the line (4 to 12 px) where the shapes of letters are longer (a loop
     of radius 5 px is 31 px around), so the two are told apart in space, at the price of a
     short stretch behind the pen that is still settling. The rule is a pure function of one
     stroke's raw points (`steady::steady`), `s` being the arc length along them:
     - *Anchors:* the stroke's two ends and every cusp. A cusp is a raw point where the chord
       arriving over 2 px of arc and the chord leaving over 2 px turn by at least 60°; of a
       run of such points (within 4 px of its first) the sharpest counts, and a point closer
       than 1 px to the start or the end is never one.
     - *The largest window:* `min(W, s − s(anchor before), s(anchor after) − s)`. Below 1 px
       the point is left as it is, so cusps and both ends stay exactly in place.
     - *Narrowed by the curve:* up to four times, a quadratic is fitted to `x(s)` and `y(s)`
       over the half-window `h` with the weights `(1 − u²)²`, the curvature `κ` at the point
       is taken from the fit, and `h` becomes `min(largest, 0.7 / κ)`, until it no longer
       shrinks by more than 3 %. Measured at the window's own scale, a small wobble averages
       out in a wide window and keeps it, while a real loop converges on 0.7 of its radius
       and is left nearly untouched.
     - *Gradual windows:* along the stroke `h` changes by at most 1 px per px of arc (a
       forward and a backward pass taking minima), or neighbours with very different windows
       would leave a kink.
     - *The position* is that fit over the final `h`, at the point, at most `EPS` from the
       raw position.
     - *The pressure* is a weighted quadratic fit of the raw pressures (after the pressure
       curve) over `min(W_P, s, total − s)`, within 0 to 1: only the two ends bound it, not
       the cusps. Tilt is left as the pen gave it.

     A stroke of fewer than 5 raw points is stored as it is. The slider sets the lengths
     (`steady::Averaging::for_smoothing`): `W` and `EPS` grow in a straight line from
     nothing to 12 px and 1.2 px at 20 (the default) and stay there above it, where the
     string comes in ahead of the averaging instead; `W_P` is `W`, at most 12 px. At a
     smoothing of 1 the window is still under a pixel and nothing is averaged. Circles of
     radius 2 to 40 px keep their radius within 0.1 % (0.02 % at most at a zoom of 0.5, 1
     and 2), and of a 0.5 px wobble on a straight line (at 100 %, the largest deviation left
     in its middle) 0 % passes at a wavelength of 3 px, 2 % at 5 px, 8 % at 8 px, 32 % at
     12 px, 82 % at 20 px and 98 % at 40 px. (The upper range first widened the window to
     40 px and the limit to 4 px at 100. On the sheet that took the slow outline's tremor
     only from 209° per 100 px at 20 to 168° at 60 and 163° at 100, made the stretch still
     settling behind the pen nearly three times as long and the cost of wide brushes on
     slow lines two to three times as large, and took the calm trailing line away from anyone whose saved smoothing was
     above 20: a filter that keeps shapes cannot take out a wobble as long as the shapes it
     keeps, and the string can, by trailing, which is what a high smoothing has always
     meant.) What it does to real strokes is in "Stroke scorecard".

     *While the stroke is drawn* (`steady::Steadier`, `editor::resteady`) the stored points
     are the steadied ones. A point's steadied value reads the raw points up to
     `2 W + 6.5` px of arc ahead of it and nothing beyond (30.5 px from a smoothing of 20
     on: its own window, the windows of the points that far ahead, which the gradual
     windows make it follow, and the 4 px run and 2 px chord that decide whether one of
     those windows ends at a cusp). A point the stroke has grown that far past is *settled*:
     it has the value the whole stroke gives it, to the bit, and is not worked out again.
     Nor is a point's narrowed window once the widest window it was narrowed from ends
     before the last stored raw point: the same raw points narrow it the same way however
     the stroke goes on, so only the points within `W` of the pen are narrowed again at
     each sample (a unit test holds every kept window to the whole stroke's). At every sample the same rule is run on the raw points with the pen's position as the
     stroke's end, for the points that are not settled; so the stroke on screen is the
     stroke that lifting the pen stores (but for an end hook, step 4), and a stroke fed
     sample by sample stores exactly
     what the rule gives the whole stroke at once (unit tests on scripted strokes, and
     `tests/stroke_quality.rs` on every stroke of the sheet). Which samples become raw
     points is decided on the raw points, so it does not depend on the steadying. A raw
     pressure that changes afterwards (the press's first contact, known late; the pen
     lifting) is followed: no point is settled while the first contact can still be
     corrected, and a correction that comes later works every point out again.
  4. **Hooks at the tips** (`hooks`; from a smoothing above 0, unless classic smoothing is
     on, whatever the brush's size). When a pen lands or lifts, its tip often skids a pixel
     or two the wrong way; a tapered tip narrows to a point, so the hook sticks out as a
     knob or a spur. The rule reads the raw points (each with the time the pen gave it), so
     the averaging steadies a stroke without its start's hook:
     - *The start* is judged once, when the raw points are 12 px long (twice `REACH`, 6 px)
       and the first contact is known (more than 60 ms and four samples after the press,
       `FIRST_SEGMENT_HOLD`): a shorter stroke or a tap is never touched. `H` is the unit chord from the first raw
       point at 6 px of arc to the first at 12 px; `B` is the point farthest back along `H`
       of those within 6 px of the start. The points before `B` are a hook, and cut, when
       `B` lies more than 0.3 px behind the first point along `H`, no point before it
       presses harder than it by more than 0.02 (the pressure is still rising) and the pen
       reached it within 50 ms of the touch-down. Until then the first segment waits:
       nothing is drawn for good, settled or kept by the tiles, so the cut takes no pixel
       back, and the live tail shows the stroke as lifting the pen would leave it, with the
       start cut that lifting would make.
     - *The end* is judged when the pen lifts, on what the start left, as the mirror image:
       `H` from the first point at `total − 12` px to the first at `total − 6` px, `F` the
       point farthest forward of those within 6 px of the end, cut after when it lies more
       than 0.3 px ahead of the last point, no point after it presses harder than it by
       more than 0.02 and the pen left it at most 50 ms before it lifted. The pen leaves a
       point with the first sample it gives at the minimum point distance from it or
       farther (`Tips::left`; the samples held back beside it do not leave it), so a pen
       that rests at the end of a line, however long, and skids as it lifts loses the skid.
       The points after `F` are dropped from the stroke as it showed: the points before it
       keep their steadied values.

     So only a tip that first runs backwards, briefly, is cut: a sideways curl, a tip drawn
     with the pressure up, a short stroke, a tap and a pen that turns back in the middle of
     a stroke stay. But a tip that turns back within about 6 px of the start (up to about
     8 px at some angles; never one of 12 px or more), drawn in 50 ms or less while the
     pressure is not falling, is cut even when it was meant: a quick tick loses most of a
     short leg of a few pixels, as a skid would; drawn more slowly, or longer, the leg
     stays. A landing pen's pressure rises, and a mouse and the MCP server give one
     pressure all along: both pass the pressure test, so the length and the time decide. (A broader rule, any sharp turn near a
     tip, cut real parts of small letters; one whose reach grew with the brush and had no
     time limit would have cut the short leg of a tick drawn with a wide marker.) Above 20
     the string takes in most skids before the rule sees them, and the start's time limit
     turns away most of those left, as the string reaches a point well after the pen did;
     it rests where the stroke ends until the pen lifts, so an end hook it leaves is cut.
     A stroke that closes on itself (`smoothing::closes`) is judged on the points left.
  5. **Classic smoothing** (the chip under the slider, its tooltip "The stabilizer as it
     was: no steadying behind the pen, no tips cut"; per brush, off by default;
     `BrushSettings::classic_smoothing`) is the stabilizer as it was before the averaging
     one, bit for bit, at every smoothing (`tests/stroke_quality.rs` holds it to what that
     engine stored for the sheet at 0, 20, 60 and 100): steps 1 and 2 alone. Nothing is
     steadied along the stroke behind the pen and no hook is cut: positions and pressures
     are stored as the jitter filter and the string give them.
- **Pressure drives** size, opacity or both (`model::Dynamics`), and every stroke records the
  response it was drawn with (`model::Engine`). By default pressure drives both width and
  opacity on the pencil and the airbrush, and the width on the ink pen, the marker and the
  eraser (`Dynamics::default_for`). The marker's tone stays even: a wide brush whose opacity
  followed pressure showed rings and wedges where it turned or crossed itself under the old
  dab renderer, so its pressure moves its width further instead (40 % to 100 %). New pencil
  strokes use engine 4 and the other brushes' new strokes engine 3 (`Engine::current`);
  strokes saved before keep the response they were drawn with (engine 3, engine 2 or the
  classic one), drawn with the current outlines. The laws are in `law` (`BrushParams::radius`
  and `tone`), `pencil` and `airbrush`. `p` is the stored pressure (after the curve, and
  steadied where the averaging stabilizer drew the stroke); a factor applies only when
  pressure drives that property:

  | Brush | Engine | Radius (share of half the size) | Tone before the stroke opacity |
  |---|---|---|---|
  | Pencil | classic | 0.5 + 0.5p | 0.10 + 0.90·p^0.88 |
  | Pencil | 2 | 0.35 + 0.65p | through (0, 0.08), (0.1, 0.24), (0.35, 0.64), (0.6, 0.88), (1, 1) |
  | Pencil | 3, 4 | 0.40 + 0.60p | a paper ridge's darkness through (0, 0.12), (0.1, 0.28), (0.35, 0.46), (0.6, 0.53), (1, 0.555) |
  | Ink pen | all | 0.15 + 0.85p | 0.08 + 0.92p |
  | Marker | classic | 0.8 + 0.2p | 0.08 + 0.92p |
  | Marker | 2, 3 | 0.4 + 0.6p | 0.25 + 0.75p (when the user sets pressure to drive it) |
  | Airbrush | classic | 0.3 + 0.7p | centre coverage of one pass 1 − (0.96 − 0.36p)^(1/3) |
  | Airbrush | 2 | 0.6 + 0.4p | centre coverage of one pass 0.08 + 0.32p |
  | Airbrush | 3 | 0.6 + 0.4p | centre coverage of one pass 0.15 + 0.75p |
  | Eraser | all | 0.4 + 0.6p | 0.08 + 0.92p |

  Engine 3 changes only the pencil, the airbrush and the taper (drawn, see "Tapered ends"); the
  ink pen, marker and eraser keep engine 2's widths and tones exactly (their ink per column at
  pressures 0.2, 0.5 and 1 is unchanged). Engine 4 changes only how a pencil stroke's spans
  combine (below, "The pencil builds up"); its widths, tones, tooth and tapers are engine 3's.
  The ink pen, the marker and the eraser keep, per pixel, the strongest coverage of the stroke
  (see "Rendering and memory"), so a stroke does not darken where it crosses or retraces
  itself; so does a pencil stroke of engines 1 to 3. The airbrush builds up, and so does the
  engine-4 pencil where it comes back over itself. The ink pen and the eraser
  follow pressure in width only (the ink pen's tone is full from a light touch). Measured by
  the `handwriting` example's `brushes` case under engine 2 (straight lines at constant
  pressure, each brush at its defaults; width is ink per column over peak alpha; alpha includes
  the stroke opacity):

  | p | Pencil 3 px: width / centre darkness / ink per column | Marker 24 px, 80 %: width / alpha | Airbrush 80 px, 60 %: width / centre alpha |
  |---|---|---|---|
  | 0.1 | 1.5 px / 0.11 / 0.16 | 11.1 px / 0.80 | 20.2 px / 0.07 |
  | 0.2 | 1.6 px / 0.25 / 0.39 | 12.5 px / 0.80 | 21.4 px / 0.09 |
  | 0.35 | 1.8 px / 0.56 / 0.99 | 14.7 px / 0.80 | 23.7 px / 0.11 |
  | 0.6 | 2.2 px / 0.83 / 1.85 | 18.3 px / 0.80 | 27.3 px / 0.16 |
  | 1.0 | 3.0 px / 1.00 / 3.01 | 24.1 px / 0.80 | 33.2 px / 0.23 |

  Under engine 3 (rendered through the MCP server, 1×): an 8 px pencil has a peak alpha of 0.36,
  0.53 and 0.60 at pressures 0.2, 0.5 and 1 (engine 2: 0.40, 0.78 and 1.0), and an 80 px
  airbrush at 60 % a centre alpha of 0.18, 0.31 and 0.54 (engine 2: 0.09, 0.15 and 0.24); the
  marker's numbers are unchanged.

  The pencil's paper is a height field fixed to the canvas (`grain`, the same paper at every
  scale). Engine 3 is graphite on paper (`pencil`): a pass never reaches black (two
  full-pressure passes of a 3 px pencil: 99th percentile 0.84, mean about 0.75), the paper's
  ridges take graphite and its pits stay nearly bare (a pit keeps 30 % of the tone at the
  line's centre, none from 85 % of the radius out), firmer pressure marks more of the paper
  (40 % at no pressure, 74 % at 0.35, 85 % at 0.6, 90 % at full pressure), and toward the edge
  the threshold rises so only the ridges take any: a light line has a broken, toothy edge and
  a firm one a clean silhouette. The tooth is a threshold with a transition about one render
  pixel wide, so it stays sharp at every zoom: the screen-resolution view shows finer tooth
  (two finer octaves of the paper), not magnified blobs. Engines 1 and 2 keep their laws: a
  pixel keeps `0.3 + 0.7·smoothstep(t − 0.4, t + 0.4, height)` of the coverage (`grain::FLOOR`,
  `grain::SOFTNESS`), the threshold `t` chosen so the share of the paper marked follows the
  engine's table, and a pit only lightens the line. Engine 2 marks 45 % of the paper at the
  lightest touch, 88 % at a writing grip of 0.35, 94 % at 0.6 and all of it at full pressure;
  the classic table is the share the first pencil's per-pixel grain marked (baked), so old
  pencil strokes keep their tone. Pressure that drives only the size draws at full darkness
  without grain. A light touch can be lifted with the pen popover's softer curve; the brush
  itself bakes in no softening.

  **The pencil builds up** (engine 4, `law::Mode::Graphite`). With a real pencil, going back
  over a line without lifting it darkens the line with every pass; under engines 1 to 3 a
  stroke kept each pixel's strongest pass, so five passes back and forth looked like one
  (measured on the installed build, a 500 px line at 0.6: darkest point 0.432 and 231 of ink
  per column for one pass, 0.435 and 236 for five passes in one stroke, 0.843 and 530 for five
  separate strokes). Engine 4 keeps the strongest value only within one *pass* of the pen
  over a pixel and composites each later pass over the passes before exactly as one stroke
  composites over another (`coverage::over`, tiny-skia's own source-over), so k passes in one
  stroke are k strokes, and graphite never reaches black sooner than stacked strokes do
  (1 − (1 − 0.555)^k at full pressure on a ridge). A span covers a pixel at the arc length of
  the pixel's foot on it; a cover belongs to the pixel's current pass when that arc length is
  less than `pencil::PASS_SAME` (1.5) *widths* from where the stroke last covered the pixel,
  starts a new pass from `pencil::PASS_NEW` (2.5) widths on, and in between is that part of a
  new pass, eased in (`coverage::combine`). The width is the line's widest mark at the render
  (`BrushParams::pass_width`: the size, 1.3 times with tilt shading, at least the 0.7 render
  pixels of the thinnest line, plus the antialiased edge, half a render pixel each side: 4 px
  for the default 3 px pencil on the canvas). Why these: within one pass, the arc lengths at a
  pixel differ only by the geometry of a turn. On the inside of a corner whose sides meet at
  θ they differ by up to the marked width times cot(θ/2), which stays under 1.5 widths for
  every corner of 67° or wider; on a straight line or a curve not at all. A distance `d`
  behind a hairpin's turn they differ by 2d: the turn's round end and the first 0.75 width of
  line behind it are one pass (no dark dot at the bottom of an n's retraced stem or the top of
  a u's retraced right stem), the legs are two passes from 1.25 widths behind the turn, and
  the second pass fades in over the half width between, so a retraced line darkens without an
  edge. An X or a figure-eight drawn without lifting darkens where it crosses, as two strokes
  crossing do, and a scribble where it overlaps itself.

  Measured through the MCP server (the real pen pipeline: the stabilizer at 20, a sample every
  5 ms), a 500 px line drawn k times back and forth in one stroke against the same legs as k
  separate strokes on the same rows of paper, darkest point (mean over 300 columns of each
  column's darkest pixel) and ink per column:

  | k | 0.3: one stroke / separate | 0.6: one stroke / separate | 1.0: one stroke / separate |
  |---|---|---|---|
  | 1 | 0.266, 124.0 / 0.266, 124.0 | 0.430, 232.4 / 0.430, 232.4 | 0.469, 340.8 / 0.469, 340.8 |
  | 2 | 0.435, 201.1 / 0.434, 200.3 | 0.638, 359.3 / 0.639, 358.9 | 0.681, 528.8 / 0.681, 527.5 |
  | 3 | 0.550, 250.6 / 0.549, 250.0 | 0.765, 451.8 / 0.767, 451.0 | 0.790, 650.4 / 0.790, 648.7 |
  | 4 | 0.664, 313.5 / 0.662, 312.9 | 0.814, 502.0 / 0.816, 499.9 | 0.834, 716.0 / 0.834, 715.6 |
  | 5 | 0.712, 337.9 / 0.711, 337.5 | 0.845, 535.7 / 0.845, 532.7 | 0.859, 765.8 / 0.860, 765.9 |
  | 6 | 0.748, 357.8 / 0.747, 357.1 | 0.861, 567.1 / 0.863, 565.6 | 0.872, 804.5 / 0.875, 804.9 |
  | 7 | 0.799, 388.3 / 0.799, 388.0 | 0.873, 594.5 / 0.875, 593.4 | 0.877, 822.8 / 0.880, 823.7 |
  | 8 | 0.808, 392.6 / 0.808, 392.6 | 0.875, 605.6 / 0.878, 603.7 | 0.882, 844.3 / 0.885, 845.8 |

  At most 0.82 levels of 255 apart at the darkest point and 0.55 % in ink. Under engine 3 the
  one-stroke column stayed at its first row (0.25 to 0.27, 0.42 to 0.44 and 0.46 to 0.47 for
  every k). `pencil_passes_tests` holds the engine to it (at 1 and 2 render pixels a canvas
  pixel, five sub-pixel heights: at most 1 level and 1 %; measured 0.75 levels and 0.56 %).

  A pass drawn once renders exactly as engine 3: lines, curves, a pressure ramp, corners of
  70°, 90° and 120°, an S, a closed circle (with the taper chip, whose start is drawn again)
  and a dot, with tilt shading and the taper, at 0.25 to 4 render pixels a canvas pixel,
  byte for byte (`pencil_passes_tests`; `tests/taper_default.rs` renders its pencil strokes
  with engine 3 and with engine 4 against the same recorded hashes). Of the sheet's 33 pencil
  strokes (see "Stroke scorecard"), the 12 that never come back over themselves render as
  engine 3 at 1 and 2 render pixels a canvas pixel; of the 21 that do (the sketch is drawn with
  strokes that go back over their lines), 15 build up, and none is lighter anywhere
  (`tests/stroke_quality.rs`).

  The stroke opacity stays the ceiling of one stroke, as for every brush: passes build up
  under it (`over` of the passes, then the opacity once), so at the pencil's default 100 % k
  passes are k strokes, and at 50 % one stroke builds up towards 50 % while separate strokes
  at 50 % build up towards black. A stroke that closes (`smoothing::closes`) judges its passes
  around its loop (`StampCtx::period`), so its end joins its start in one pass and the seam
  does not darken. Limits: a pixel remembers only where the stroke last covered it, so a
  closed stroke that also crosses its start in its middle (a figure-eight begun on its
  crossing) shows that crossing one pass darker than two strokes would; the pen grinding round
  within its own width covers the pixels under it without leaving them, which is one pass,
  as holding the pen still is; and a pass is judged on arc lengths stored to a quarter of a
  canvas pixel modulo 16,384 px, so on an open stroke a pixel the pen comes back to after a
  multiple of that, within a pass's reach, is taken for the same pass. A closed stroke's loop
  shorter than that stores its arcs modulo the loop (`coverage::Passes::arc`), so its join
  stays one pass at any length up to 16,384 px (a frame drawn round an A4 page in one stroke
  is about 12,000 px); a longer loop is judged as an open stroke, and its join can show one
  pass darker.
- **Tilt shading** (off by default for every brush; `law::TILT_FROM`): only a pen leaning
  past 0.75 (0 upright, 1 flat) shades, eased in: the stroke broadens up to 1.3 times, lightens
  up to 15 %, and softens its edge only when the pen is nearly flat. A writing grip (a lean of
  0.5 to 0.7) renders exactly as without tilt. This is decided when a stroke is drawn, not
  stored, so pencil strokes saved with `+tilt` under the older, much stronger response (2.5
  times broader, 60 % lighter, soft) render with the new one.
- **Tapered ends** (the ink pen's default, a chip for every brush; `feel::Tapers`): each end
  narrows to a point over the stroke's **taper length**, 2.5 brush sizes by default
  (`model::TaperLength`, `feel::TAPER_SIZES`; at least 3 canvas pixels), at most 30 % of the
  stroke's length each, following `1 − (1 − u)²` (steepest at the tip, flat where it meets
  the body); where the two ends meet the thinner wins, so a short stroke keeps its body. The
  taper is drawn, not stored: it scales the radius from the arc length when the stroke is
  rendered, so it is not in the stored pressures, and the stroke records it as `+taper` in
  `dynamics`. The engine-3 pencil also lifts off to a point over 2.5 sizes and touches down
  crisp, without the chip (`pencil::tapers`); that lift-off is not the taper length's, and
  where both apply the longer of the two wins. Strokes of engines 1 and 2 had their
  taper multiplied into their stored pressures (down to 35 % at the tip) and are drawn as
  stored. While the pen rests on a stroke's first point, that point follows the press, so the
  stroke leaves with the pressure the pen has when it moves off (a slow start does not begin
  with a blob); a tap's dot keeps the strongest pressure.
  - **Taper length** is a brush setting, from 1 to 8 brush sizes in steps of 0.5, 2.5 by
    default (what every taper was before it was a setting, so nothing changes until someone
    moves it). It is the slider **Taper length** under the **Tapered ends** chip, shown while
    the chip is on, kept per brush (`taper_length` in `ui.imagination`; `Editor::set_taper_length`;
    the MCP server's `set_brush` and `canvas_info`; `stroke_score --taper-length`). A 6 px pen
    tapers over 6, 15 or 48 px at 1, 2.5 or 8 sizes. The longer taper gives a long stroke an
    elegant entry; a small letter has little room for it (each end still takes at most 30 %
    of the stroke, so the letter keeps its body, and its ends are shorter than the setting).
    The steepest taper (1 size) is a little fuller than the profile, the envelope of the
    circles swept along it; from 2.5 sizes the outline follows the profile to within 3 % of
    the width. A long taper costs a wide brush time while the stroke is drawn: the stroke is
    redrawn whole at every sample until it is 3⅓ tapers long (see "Live stroke latency":
    4.5 / 5.9 ms per sample for a 120 px marker at 8 sizes).
  - **Each stroke records the length it was drawn with** (`Dynamics::taper_length`, written as
    `taper_length`, see "Storage format"), so moving the setting later changes only the strokes
    drawn after, never the ones in the drawing. The length is the default whenever the ends are
    not tapered (`Dynamics::with_taper`), so strokes that look alike compare equal.
  - **Live strokes and the length.** The tapers (`BrushParams::tapers`) are the only place that
    reads it, so the live stroke, the tiles and the committed stroke agree for every length: a
    segment is drawn for good once the tapers can no longer reach it, `unsettled` grows with the
    length, and `settled` stays monotone in the stroke's length, as `editor::least_lengths`
    needs (a test draws strokes of lengths around the thresholds at 1, 2.5 and 8 sizes and
    checks that the last frame before the lift is the committed stroke). An end hook cut at the lift (see "Hooks at the tips") moves the tapered end,
    which now reaches `REACH + length × size` from the shown end.

These (each brush's stabilizer as `"classic_smoothing"`: without it, in settings saved
before the averaging stabilizer, off; its taper length in brush sizes as `"taper_length"`:
without it, in settings saved before the length was a setting, 2.5, and a number out of range
or between two steps is read as the nearest length), with the pressure curve, whether the puck shows and where it
sits (`puck_at`: `x` and `y` from 0 to 1; missing or out of range, the corner), are the
settings that follow the user (`prefs::Prefs`): kept in the app settings as `ui.imagination` (validated by
`gitaverse-app-settings`) through the view model's `ImaginationPrefs` contract
(`BridgeImaginationPrefs` over the window's `GitBridge`, or `MemoryImaginationPrefs` without a
core), saved 400 ms after the last change and when the view goes away, and restored in every
drawing and tab. The curve is `"pressure": {"firmness": …, "min": …, "top": …}`; settings saved before the curve had a top have none, which reads as 1 (the curve they were saved with), and stay valid. They carry `"brush_rev": 3` (`prefs::BRUSH_REV`). Presets saved before revision 2 have their pencil brought to the current defaults once (opacity exactly 0.9 becomes 1, tilt shading on becomes off); presets saved before revision 3 have the marker's opacity exactly 0.5 become 0.8 while its `"pressure"` is still `"size"`, and the airbrush's `"pressure": "opacity"` become `"both"` (`prefs::migrate_rev3`). Any other value, and any value the user chose, stays; the pressure curve is never migrated. Switching brushes restores each brush's own settings.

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
  from -1 to 1. A point is stored after the pressure curve and the stabilizer: with the
  averaging stabilizer its position and its pressure are the steadied ones, and its tilt
  the pen's (strokes of engines 1 and 2 also have the ink pen's taper in their pressures).
  So what is stored is what was drawn. How a stored stroke looks (the brushes' response to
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
- **Engine:** a stroke drawn since engine 2 has `"engine": 2`, `3` or `4` after
  `dynamics` (or after `opacity` when it has none), for example `"dynamics": "both", "engine":
  3`: the pressure response it was drawn with (see "Pressure drives"). New pencil strokes get
  engine 4 and the other brushes' new strokes engine 3 (`Engine::current`).
  A stroke without the key has the classic response. Every engine is drawn by the same vector
  renderer (see "Rendering and memory"), so files written before read as before and look as
  good or better; only a stroke's laws depend on its engine, and those of engines 1 and 2 are
  kept. Engine 3 is a new number rather than a change to engine 2 because its pencil and
  airbrush laws differ: drawing old strokes with them would change their width and tone. The
  key did not bump `version`: a build before engine 2 ignores the key and draws such a stroke
  with the classic response, and drops the key if it saves the file; the points are kept. An
  engine this build does not know refuses the file (`FormatError::Invalid`), so it is never
  saved over (a build that knows only engine 2 refuses a file with engine-3 strokes).
  Engine 4 is a new number for the same reason: its pencil builds up where a stroke goes over
  itself, so an engine-3 pencil stroke drawn with it would darken where it retraces itself.
  Only the pencil writes it, so a drawing with no new pencil strokes is written exactly as
  before and a build that knows only engine 3 still opens it; one with an engine-4 stroke it
  refuses and never saves over. Strokes of every earlier engine keep their number and their
  bytes (an engine-3 drawing with retraced pencil strokes, opened, rendered at 1×, a Retina 2×
  and ¼ and saved again by this build: the pixels and the `drawing.json` of the build before,
  byte for byte). Engine 4 on another brush (never written) has engine 3's laws and is written
  back as 4.
- **Taper:** `dynamics` ends with `+taper` when the stroke's ends are drawn tapered, after
  `+tilt` when both are on (`"size+taper"`, `"both+tilt+taper"`; only that order is read). A
  tapered stroke always has a `dynamics` key. This build never writes it on strokes of engines 1
  and 2 (their taper is in their pressures), so their lines are byte-identical after a load and save.
- **Taper length:** a tapered stroke whose ends are not the default 2.5 brush sizes long has
  `"taper_length"` after `engine` (or after `dynamics`, or `opacity`, when those are not
  written), in brush sizes from 1 to 8 in steps of 0.5, for example `"dynamics": "size+taper",
  "engine": 3, "taper_length": 4.5`. A stroke at the default is written exactly as before the
  key existed, and a stroke without the key has 2.5, so every existing file reads, renders and
  saves byte-identical. It follows the policy of `dynamics` and `engine`: the key did not bump
  `version`; a build that predates it ignores it, draws the stroke with the 2.5-size taper it
  always drew, and drops the key if it saves the file (the points and `+taper` are kept); a
  number off the grid (9, 0.5, 2.25) refuses the file like an engine this build does not know
  (`FormatError::Invalid`), so it is never saved over; and a length on a stroke without
  `+taper` is read and not kept, as `"engine": 1` is. The length is a key of its own, not part
  of the `dynamics` name, because a name this build does not know refuses the whole file: an
  older Gitaverse would not open a drawing for one stroke's taper length, where an ignored key
  costs only that stroke's taper length if the older build saves.
- **`preview.png`** (`preview`): the first page, whichever page is open, as the canvas shows
  it shrunk to 512 pixels on the long side by area averaging (`minify`, see "Zoomed out" in
  "Rendering and memory"): each thumbnail pixel is the mean of the canvas area it covers, so a
  thin line keeps its ink wherever it falls on the thumbnail's grid. The layer cache's three
  buffers are composited a few rows at a time (integer source-over) and averaged as they go,
  so no canvas-sized buffer is made. When the first page is the open one this is done from its
  cache on the foreground when a save starts (`preview::source`: 4.5 to 4.8 ms for
  2560 × 1600, 9.7 to 10 ms for an A4 page, 7 ms for 5,000 strokes on two layers; the bilinear
  thumbnail before took 4.8 to 5.0, 5.6 to 6.6 and 4.9 ms), and the PNG is encoded in the
  background (0.5 to 1.1 ms). When another page is
  open, a layer cache of the first page is built in the background as the editor builds one
  when it shows a page (split at its top layer) and read the same way (`preview::render_page`:
  5 to 68 ms for the sketches measured, 0.96 s for 5,000 strokes, three canvas buffers while
  it runs), so the bytes are those of the page open; and while the first page has not changed
  since the tab last saved its thumbnail (its id and `Editor::page_revision`), the file is
  left as it is. The unsaved edits written when the tab closes (`ImaginationView::flush`) go
  to `drawing.json` first and that render comes after it (`Library::save_preview`); when the
  app quits it is left out and `preview.png` stays as it was until the drawing's next save,
  because GPUI gives the quit hooks 200 ms (`SHUTDOWN_TIMEOUT`) and then drops them, and a
  render that used that time up would lose the drawing's own write. The bytes depend on the layer the cache is split at only where translucent
  layers overlap (none of the sketches measured; a level or two in a fifth of the pixels of a
  synthetic page of 5,000 strokes on two translucent layers). Before, each thumbnail pixel
  blended the four canvas pixels nearest its centre (a bilinear filter): on the default canvas
  that is every fifth canvas pixel, and a 1.4 px line vanished at 33 of 60 sub-pixel heights;
  on the real sketches 44 to 46 % of the thumbnail pixels along pencil strokes held under a
  third of their ink, so handwriting came out dotted. Measured with the thumbnail check's
  scripts on the same drawings (`examples/preview_probe.rs` writes the pictures), each line's
  ink per thumbnail column against its width × the scale: 0.98 to 1.02 for every line of the
  sweeps (0.00 to 3.54 before), and no thumbnail pixel along a stroke of the sketches under a
  third of the area average's ink. Drawing the thumbnail from the vectors instead
  (`export::thumbnail`) also gives even lines, but its least radius of 0.35 pixels makes thin
  lines darker than the canvas (1.3 times the ink on the pencil sketches, 1.7 on the A4 page,
  2.5 for a 1.4 px line on the default canvas) and costs a render of every stroke (109 ms for
  5,000 strokes); the paper tooth comes out as its mean either way.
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
closes) and when the app quits (without the first page's full-size thumbnail render, see
"`preview.png`" in "Storage format").

## Rendering and memory

Strokes are drawn as vector outlines into tiny-skia pixmaps (premultiplied RGBA), not as dabs
(engine-independent: every stroke of every file is drawn this way; only the laws differ per
engine). Three steps:

1. **The curve** (`smoothing::segment_curve`): one cubic Hermite segment between consecutive
   stored points, read from at most two points behind and three ahead (`smoothing::REACH`).
   It keeps corners: a C1 spline through a corner that fell between two samples (a fast
   stroke) bulges before it and wobbles after it. A turn of at least 100° at one point, or of
   at least 15° and twice the neighbouring turns plus 10°, with chords of at least 3 canvas
   pixels (0.5 when both sides run straight), splits the tangent there, so both sides run
   straight into the corner and the round join draws it; a turn spread over several points
   gets one direction weighted as Akima's, so a straight side stays straight; and each
   tangent is shortened by the cosine to its chord (tension), so a cut corner is rounded
   inside its triangle. On the judge's corner strokes (ink 4 px, smoothing 0, 3000 px/s) the
   overshoot went from 0.22–0.37 px to none. Pressure and tilt follow a monotone cubic
   (Fritsch–Carlson) over the arc length, so they change smoothly and never overshoot.
2. **The spine** (`outline`): each segment is flattened at the render scale into *spans*, each
   the round cone between two discs (their convex hull), as many as keep the chord within
   tolerance of the curve and the radius changing gently. A knot's radius is the brush law's
   at the render scale (at least 0.35 render pixels, so thin lines stay visible in the
   thumbnails drawn from the vectors)
   times tilt shading times the taper's share (`feel::Tapers::factor`, from the arc length).
   The union of the spans is the outline: variable width, round joins, tips that reach a
   point. A stroke that ends on its start (`smoothing::closes`) has no end taper and joins its
   start. Airbrush spans run on across several stored points while the path is straight, or
   circles within a sixth of the radius.
3. **Coverage** (`coverage`): every pixel's coverage computed exactly from the spans that
   reach it, the box-filtered signed distance to the round cone (`min(2r, clamp(0.5 − sd))`),
   so a line thinner than a pixel keeps exactly its width as ink and a tip fades to nothing.
   Pixels more than 0.55 px inside are set without the distance math, and in a Solid stamp
   the columns the span before set that way are skipped without being read (a wide brush's
   next span lies mostly inside the one before; a unit test holds the bytes to those of
   stamping the spans one at a time). It goes into a
   per-stroke state the size of the stroke's bounds, 4 bytes a pixel, combined per pixel in one
   of four modes (`law::Mode`), then turned into colour once (`coverage::resolve`, dithered) and
   composited with the stroke opacity (`destination-out` for the eraser):

   - **Solid** (ink pen, marker and eraser while pressure drives only their size, without tilt
     shading): the maximum over spans. A stroke does not darken where it crosses or retraces itself, a dot
     is as dark as a line and the stroke opacity applies once.
   - **Shaded** (the pencil before engine 4, and the others when pressure drives their opacity
     or tilt shades): also the maximum,
     but a pixel's tone comes from the stroke's own cross-section through it (the span whose
     axis it projects into, a joint's wedge, or the end caps), never from a neighbouring disc,
     so a pressure ramp has no steps ("stacked coins" under the dab renderer). The pencil's
     paper tooth shades there (`pencil::shade`).
   - **Graphite** (the engine-4 pencil): Shaded within one pass of the pen over a pixel, and
     each later pass composited over the ones before as a stroke over a stroke (see "The pencil
     builds up" in "Pressure drives"). The state holds, per pixel, the passes before the
     current one composited (a byte), the current pass's strongest value (a byte) and the arc
     length of the latest cover (a `u16` in quarter canvas pixels): the 4 bytes Solid and Shaded
     use one of, so no buffer grows. A pixel with no second pass resolves to its current pass's
     value, Shaded's byte. It costs per pixel what Shaded costs where Shaded works out a value,
     plus reading and writing the state; what it gives up is Shaded's skip of a pixel already at
     a span's strongest tone, since a later pass darkens it (it still skips working out the
     shade of a pixel the same pass already holds at that tone).
   - **Deposit** (airbrush): optical depth, the exact line integral of the kernel along the
     spans (the limit of infinitely dense dabs, so no dab stripes), summed in fixed point
     (1/65536) and turned into coverage once, `1 − exp(−D)`, so flow builds up where a stroke
     passes over itself. Engine 3's kernel is `e^(−3ρ²)` less the line meeting it at the
     radius with the same slope (no rim); engines 1 and 2 keep their `(1 − ρ)²` falloff. From
     a radius of 48 render pixels the depth is worked out on a coarser lattice (up to a 24th of
     the radius, at most 8 pixels) and interpolated bicubically. It composites in fixed point
     with a per-pixel, per-channel rounding offset (`coverage::composite_deposit`), so stacked
     passes leave no contour rings or streaks (8 parallel passes: 0.03 levels of row spread,
     0.23 with a plain blend; parallel passes a quarter of the size apart: 1.7 % stripe
     contrast, 8.6 % under the dab renderer).

A segment's spans are a pure function of the points it reads, their arc lengths, the stroke's
length (only through the taper), the scale and whether it closes, all in `f32` in a fixed
order in global render coordinates. The maximum (Solid, Shaded) and the sum (Deposit) are
commutative and associative, so their pixels do not depend on the order or the batching of the
spans. Graphite's combine depends on the order (which pass came first), and on nothing else:
a pixel's state is a pure function of the spans that cover it, taken in the stroke's order
(the arc lengths they cover it at, their values), of the stroke's thresholds at that scale and
of its loop when it closes. So every consumer stamps a stroke's spans in their order and
*continues* a pixel's state rather than merging two states: the full render, exports and
thumbnails stamp them in order into one state (`raster::render_span_runs`, a tile's runs
ascending, the spans left out touching none of its pixels); the live state takes the final
segments in order (`raster::draw_segment`), and the provisional tail starts as a copy of it
and replaces it where it lies (`raster::draw_tail`, `coverage::merge`); the screen-resolution
tiles keep, per tile, a state of the spans of settled points and stamp the rest after them
into a copy (`detail`). Then, for every mode, the pixels do not depend on how the spans are
batched (unit tests stamp a retracing pencil stroke whole, a span at a time and in runs of 2,
7 and 64: the same bytes): the live stroke, drawn a segment at a time with a provisional tail,
has the pixels of the committed one at every sample, the canvas's (to the byte) and the Retina
tiles' (to a level of a channel where frames are built from changed rectangles, as for every
brush); segments drawn for good are never drawn again, since a segment is final only once
nothing after it can reach back (below, "What is final"): the state they leave stays, and the
spans after them continue it (raising a pixel, or, for the engine-4 pencil, darkening it with a
later pass, as on paper, live and committed alike); and renders are deterministic.
The same walker (`raster::SpineWalker`) drives the full render, the live stroke
(`raster::draw_segment`, `raster::draw_tail`), the screen-resolution tiles
(`raster::render_span_runs`) and exports at any scale (`raster::render_stroke_scaled`).

Measured against the dab renderer (50f9839) on the same engine-2 drawings and probes: tips
narrow to 5–6 % of the body's width half a pixel before their last inked column (21–26 %
before, a round knob) and to 1–2 % at the path's end (45–61 %); a pressure ramp's largest
step between neighbouring columns is 0.5–0.8 levels over its slope (1.5–2.5 before); edges
are as sharp (10 % to 90 % in 0.8 device pixels at 200 % on a Retina screen); a solid
brush's figure-eight crossing at 50 % opacity stays exactly as dark as its body.

**Paper grain** (`grain`). The pencil's paper is a 256 × 256 texture, one texel per canvas
pixel, repeating over the canvas: an integer hash per texel (0.3) mixed with value noise on a
lattice of 2 texels (0.7), rank-normalized so its values spread evenly over 0 to 1, with two
finer octaves (0.5 and 0.25 canvas pixels) for the tooth seen when zoomed in. Each render
scale of the detail tiles gets its own view of it (`grain::Paper`): octaves narrower than
about a render pixel widen the step instead, and the heights are equalized so a threshold
marks the same share of the paper at every scale. The canvas, the live stroke, exports,
thumbnails and the screen-resolution tiles all show the same paper. Below half scale (the
thumbnails drawn from the vectors) the tooth is drawn as its mean; `preview.png` and the
zoomed-out canvas average the canvas's own tooth instead.

**Detail view** (`detail`, used by `viewport`). Zoomed in past one device pixel per canvas
pixel (above 50 % on a Retina screen, above 100 % elsewhere), the canvas is drawn from the vectors at screen
resolution instead of magnifying the layer cache. The view keeps three sets of 256 × 256 tiles
(the paper and the layers below the active one, the active layer, the layers above) at a scale
`s`, the smallest √2^k (√2 to 64) at or above the device zoom, each with a 2-pixel apron.
Once the zoom has stayed put for 300 ms (the canvas view calls `Viewport::settle`), the tiles
are drawn again at the device zoom itself and copied pixel for pixel, so edges are as sharp at
180 % on a Retina screen as at 200 % (10 % to 90 % in 0.8 device pixels at 30°, against 1.17
for tiles at 4 scaled to 3.6); while the zoom moves from there those tiles serve as long as
they are at most √2 finer than it. While a stroke is drawn, a frame composites only where its
spans changed, in the tiles whose resolved pixels it could not keep (the inside of a wide
brush, behind its end, keeps them). A
tile is drawn into the frame as its own rectangle through a bilinear pattern without
anti-aliasing, so every device pixel belongs to one tile and no seam shows at any rotation.
Tiles follow the layer cache's signals (`LayerCache::outer_revision` for below and above,
`LayerCache::layer_epoch` for the active layer; strokes added to the active layer are drawn
into its tiles), and tiles more than one tile away from the view are dropped. A stroke's spans
are made once at the tiles' scale, and each tile draws only the runs of them that reach it
(`raster::render_span_runs`), so a long stroke costs its own pixels, not its length times the
tiles. While a stroke is drawn, the cache holds what lifting the pen would commit
(`LayerCache::live_strokes`, built by the same code as `Editor::end_stroke`, and only while the
last frame drew from it, `LayerCache::wants_live_strokes`; a frame that finds none yet shows
the layer cache's display instead); the tiles it touches are shown with it composited in,
each keeping the spans that stopped changing in a state of its own, so a frame draws only the
newest ones. Its spine is walked again each frame only from the first segment that is not yet
final. A span is kept only when the points it reads are ones the averaging stabilizer will not
move any more (`LayerCache::live_fixed`): a span that merely stayed the same for a frame while
its points were settling would be taken back at the next, and the tile's state drawn again
from the stroke's start. Measured with a scripted shaky row of zigzags and loops, 1,280 pen
samples of the 24 px marker at Retina 180 % (frame and image, p50 / p95 / p99 / largest):
1.0 / 1.4 / 1.5 / 3.5 ms with this, 1.0 / 3.6 / 36 / 49 ms without it (the pencil:
0.5 / 0.7 / 0.8 / 2.5 ms, and 0.5 / 0.7 / 7.6 / 10 ms). On a smooth stroke, where kept spans
seldom change, it costs a little instead (see "Live stroke latency" below: the Retina frames
of `examples/latency.rs`). When the pen lifts, those states become the stroke's marks in
the active tiles, so the commit draws only the last spans and lifting the pen changes no
pixel; a stroke whose end hook is cut when the pen lifts (step 4 of "Smoothing") is not the
stroke the tiles held, and is drawn into them whole. The tiles of a frame
are capped at 160 MiB, the states of the stroke being drawn included (a tile with no room left
for one draws the stroke's spans again each frame); past that a lower step is
used, and below √2 the layer cache is shown. Below one device pixel
per canvas pixel the layer cache's buffers are area-averaged (see "Zoomed out" below); from
there on, with `GITAVERSE_IMAGINATION_DETAIL=0` or past the tiles' budget, they are drawn
with bilinear filtering, nearest-neighbour only from 8 device pixels per canvas pixel.
On screen at 180 % on a Retina display, with the settled tiles, a 30° edge goes from 10 % to
90 % in 0.80 device pixels (1.17 for tiles at 4 scaled to 3.6), and a horizontal edge crosses
one pixel per column (`detail` test `edges_are_sharp_on_a_retina_screen`).

**Zoomed out** (`minify`, used by `viewport` and `preview`). Below one device pixel per canvas
pixel (under 100 % on a screen of scale 1, under 50 % on a Retina screen), each device pixel
is the area average of the canvas it covers: the mean of the canvas pixels under its
footprint, those at the footprint's edge weighted by how much of them it covers. A bilinear
filter, which drew the layer cache's buffers there before, reads only the four canvas pixels
nearest each device pixel's centre, so below half size it skips canvas pixels: a thin line
showed where it crossed a sampled row and broke into dashes or vanished between. The work is
separable and reads the cache's buffers directly, a row at a time, in `f32` in a fixed order:
for each device row the canvas rows its footprint covers are summed with their weights, then
each device pixel sums the columns its footprint covers. A device pixel's value depends only
on its own footprint, so the rectangles a live stroke changes come out exactly as in a frame
drawn whole, and the live stroke's frame is the committed one (unit tests, every brush). An
unturned view (or one turned by 180°) is averaged straight into the frame. A turned view is
averaged onto a grid aligned with the canvas at the zoom (the part of the canvas the
rectangle shows, a pixel more for the filter), and that grid is drawn through the rotation
with bilinear filtering at one device pixel per grid pixel, which keeps the ink as the view at
100 % does; a rectangle redrawn that way may differ from the whole frame by a level. Nothing is
kept between frames and there are no mip levels: a frame needs a row of floats as wide as the
part of the canvas it reads, and a turned one also the grid (2.9 MiB for an A4 page fitted at
29 %). Measured on renders of the MCP server's viewport at scale 1 against the exact area
average of the same canvas, the ink of each 8 × 8 block of view pixels that holds ink, as a
share of the area average's, before and after: an A4 sketch at 43 % 0.26 to 1.18 and 0.99 to
1.01, at 25 % 0.54 to 1.41 and 0.99 to 1.01; a pencil sketch on 2560 × 1600 at 25 % 0.21 to
1.66 and 0.99 to 1.01; 60 thin ink and pencil lines at sub-pixel heights at 25 % 0.00 to 2.01
(27 % of the view pixels on ink under a third of the area average's) and 0.99 to 1.00 (none).
Unit tests hold a 1.4 px line at 30 sub-pixel heights to within 3 % of its ink at 80, 60, 43,
30, 25 and 17 %, and turned (30°, 63° and 40°) to within 5 %. The cost, from
`examples/latency.rs` in a release build, before and after: fitted at 1600 × 1000 (57.5 %) a
live frame and its image are unchanged for the pens (0.09 ms p50 and p95) and cheaper for the
wide brushes (the 300 px airbrush 0.65 and 0.50 ms p50, the 500 px eraser 0.33 and 0.25), and a
frame from a fresh viewport went from 46 to 25 ms (tiny-skia's bilinear pattern is worked out
per pixel in floating point; the average reads each canvas pixel once). An A4 page fitted on a
1920 × 1080 screen of scale 1 (29 %): live frames 0.11 ms either way, a fresh frame 29 and
28 ms. The same page turned by 15°: the pens 0.11 and 0.12 to 0.13 ms, the airbrush 0.16 and
0.23, the 300 px airbrush 0.69 and 1.39, the 500 px eraser 0.36 and 0.63 ms, and a fresh frame
32 and 47 ms, since the grid is averaged before it is drawn. The Retina view at 180 % (tiles)
is unchanged.

Input is steadied before it is stored: a one-euro filter against jitter, above a smoothing
of 20 a pulled string, then the averaging stabilizer along the stroke and the hooks at the
tips cut, unless a brush has classic smoothing (see "Pen-only navigation and the pen's
feel").

**Layer cache** (`cache.rs`). Memory does not depend on the number of layers. The cache holds:

- `below`: the paper and every layer under the active one, composited;
- `layer`: the active layer alone;
- `above`: every layer over the active one;
- while drawing, a `display` buffer and a `live` state buffer (the stroke's final segments).
  The newest part of the stroke, which the next sample can still change, is a small
  provisional tail (`raster::LiveTail`, the size of its own bounds) merged over `live` into
  `display` and replaced at every sample (it starts as a copy of `live` where it lies, so a
  Solid or Shaded tail already holds the maximum, and the pencil's tail continues the passes
  `live` holds and replaces it there). It is drawn as the stroke would be committed if
  the pen lifted now (finished at the pen's raw position, with its end taper, or as a tap's
  dot, and without a start hook lifting would cut), so the stroke reaches the pen and
  lifting it changes no pixel. The one exception is an end hook (step 4 of "Smoothing"): it
  is cut when the pen lifts and not before, since a pen that turns back may go on, so the
  tail shows it while the pen is down. Then the committed stroke is the one shown without
  the hook's points, which lie within 6 view pixels of its end, and the pixels that change
  are the hook's, the few segments' before it whose curve read it, and a tapered end's,
  which now ends where the hook began (on a stroke too short for a whole start taper, the
  start taper too, which follows the length). Unit tests hold both sides: no pixel changes
  without an end hook, and only those with one; and `tests/stroke_quality.rs` holds every
  stroke of the sheet to it (65 strokes, 6 with an end hook, with their own brushes and as
  a 24 px marker).

  **What is final** (`Editor::refresh_live`). A segment goes into `live` for good once none
  of the points its curve reads (two behind, three ahead) can change any more: none is the
  last stored point, the start's hook is judged (nothing is final before), and with the
  averaging stabilizer all of them are settled (the tail is
  then at least the 30.5 view pixels that are still settling behind the pen from a
  smoothing of 20 on; with classic smoothing it is the last three segments). The
  brush's law must also say that the tapers and the airbrush's dwell can no longer reach
  the segment (`BrushParams::settled`), nor, for the engine-4 pencil, a new pass round a loop
  the stroke may yet close (its end stays out of the final part for at least
  `pencil::PASS_NEW` widths at canvas resolution, 10 px for the 3 px pencil where its lift-off
  is 7.5: a stroke that closes judges its passes round the loop, so a pixel by its start that
  its end covers again is in the same pass, which only a segment within that reach of the end
  can see; `pencil_passes_tests` holds it with a loop whose end runs on past its start and
  hooks back onto it, whose live state would be 14 levels off by its start with only the
  lift-off kept out), which is a matter of the stroke's length: with the
  averaging stabilizer the length of the part still settling changes a little either way,
  so the law is asked with a length the stroke cannot fall short of (`editor::least_lengths`:
  the arc length at the last settled point, plus how far the farthest raw point since lies
  from it, less the farthest the stabilizer moves a point). Unit tests draw a scripted shaky
  stroke with the ink pen, the pencil, a tapered marker and the airbrush and compare, at
  moments along the way, the `live` buffer with the committed stroke's first segments to
  the byte, and the last frame with the committed stroke. A pencil stroke that goes four
  times along one line and then draws a figure-eight across it is held, with either
  stabilizer, to the display being what lifting the pen would commit at every sample, to the
  byte, and on a Retina screen at 180 % to the tiles' frame being a fresh render of that
  stroke every third sample, to a level of a channel.

That is at most 5 canvas buffers, whether the drawing has 1 layer or 100, however deep its groups
nest and however many pages it has: the cache holds the current page only, and switching pages
rebuilds it (a save made while another page than the first is open builds a cache of the first
page for its thumbnail, three more buffers on the background executor until it is drawn, see
"`preview.png`" in "Storage format"). A group's visibility and opacity are applied to each of its layers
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
the newly final segment's spans into the `live` buffer and recomposites only that rectangle of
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

The last column redraws the stroke's provisional tail at every sample (the editor's part was
0.03 to 0.08 ms, 0.8 ms for the airbrush's large soft dabs, under the dab renderer). On the same machine and day the
code before the tail measured 0.43 / 0.68, 0.42 / 1.93, 0.35 / 0.62 and 0.71 / 1.51 ms, so the
middle column's numbers are from a faster run.

A frame drawn whole (the view moved) still costs about 28 ms, 60–70 ms with a fresh viewport
whose view-resolution buffers are built too, plus 2.5–4 ms for a whole image (in the build of
that table; in a release build a fresh viewport's frame took 46 ms with the bilinear filter
and 25 ms since the zoomed-out view is area-averaged, see "Zoomed out"). GPUI's texture
upload of the 6 MiB frame and the display's refresh come on top and are not measured.

Under the dab renderer, with capsules, the grain texture and the live strokes for the detail view, the same run
measured per-sample totals p95 of 0.38, 0.40, 0.44 and 1.18 ms (ink pen, pencil, marker,
airbrush; 0.45, 0.46, 0.53 and 1.40 ms before on the same day). The example also draws on a
Retina window at 180 % (1512 × 982 logical pixels at scale 2, a 3024 × 1964 frame, every layer
from detail tiles): frame and image p95 4.39, 4.16, 6.34 and 10.89 ms (7.28, 4.60, 7.66 and
11.25 ms before, magnifying the layer cache); a fresh viewport there renders every visible tile
(195 to 525 ms, the airbrush's large soft dabs the slowest). Last it draws on an A4 page
(2480 × 3508) fitted on a 1920 × 1080 screen of scale 1, as it is and turned by 15°, where the
view is area-averaged (see "Zoomed out"). A 30 s hatching stroke at 200 Hz
(about 24,000 canvas pixels) at Retina 180 % keeps its frames at 3–4.5 ms (pencil, ink pen,
marker) and 10 ms (airbrush) from its first second to its last, and the frame after the pen
lifts takes 0.17–0.21 s; a fresh frame with that stroke in view takes 0.5–0.6 s (pencil, ink
pen), 1.3 s (marker) and 9.5 s (airbrush, whose soft dabs at 4 pixels per canvas pixel cover
16 times the pixels they cover at canvas resolution). Rendering the memory test's
drawing (below) at canvas resolution took 1.18 times as long as with the dabs and per-pixel
grain of before (1.73 s against 1.47 s, opt-level 3).

With the vector renderer (same example and settings; the machine was noisy, the ink pen
measured 4.2 ms at Retina against about 3.0 in a quieter run), per-sample totals p50 / p95 at
1600 × 1000: ink pen 0.37 / 0.70 ms, pencil 0.43 / 0.68, marker 0.85 / 1.34, airbrush
1.52 / 2.10, a 300 px airbrush 4.87 / 7.82 and a 500 px eraser 4.82 / 5.94 ms. At Retina 180 %:
ink pen 4.18 / 6.69, pencil 3.72 / 5.83, marker 4.05 / 5.48, airbrush 9.44 / 13.31 (9.0 /
11.7 with the dabs), 300 px airbrush 56 / 78 and 500 px eraser 34 / 43 ms (2 / 144 with the
dabs). A frame keeps only what the new spans change: the canvas view recomposites only the
changed pixels in 16-row bands, a tile the unfinished end cannot change keeps its pixels,
and the unfinished end starts as a copy of the drawn state so pixels already at full are
skipped. Wide brushes at Retina are still the slowest case.

With the averaging stabilizer the editor steadies the points that are not settled at every
sample, and the stroke's unfinished end is longer (see "What is final"). The same example in
a release build (`cargo run --release -p gitaverse-ui-imagination --example latency`) on one
machine, before (the engine before the averaging stabilizer, which classic smoothing is) and
after, the editor's part per
pen sample, p50 / p95 (after: the same in three runs, give or take 0.01 ms; the 500 px
eraser's after is with the Solid stamp's skip of the span before, see "Coverage", which
took it from 1.18 / 1.29 ms at 1600 × 1000 and 0.96 / 1.20 ms at Retina):

| Brush | 1600 × 1000, before | after | Retina 180 %, before | after |
|---|---|---|---|---|
| Ink pen | 0.01 / 0.02 ms | 0.02 / 0.03 ms | 0.01 / 0.02 ms | 0.02 / 0.02 ms |
| Pencil | 0.01 / 0.02 | 0.03 / 0.03 | 0.01 / 0.01 | 0.02 / 0.02 |
| Marker | 0.02 / 0.03 | 0.03 / 0.04 | 0.02 / 0.02 | 0.02 / 0.03 |
| Airbrush | 0.14 / 0.24 | 0.21 / 0.33 | 0.12 / 0.18 | 0.15 / 0.23 |
| Airbrush 300 px | 0.71 / 1.23 | 0.87 / 1.52 | 0.69 / 1.06 | 0.79 / 1.25 |
| Eraser 500 px | 0.71 / 0.81 | 0.69 / 0.79 | 0.55 / 0.88 | 0.53 / 0.77 |

The frame and its image are as before at 1600 × 1000 (0.09 / 0.10 ms for the three pens). At
Retina 180 % the tiles keep fewer spans of the stroke being drawn (only those of settled
points), so a frame stamps a longer end: ink pen 0.70 / 1.01 ms (0.66 / 0.96 before), pencil
0.65 / 0.93 (0.60 / 0.87), marker 0.99 / 1.56 (0.90 / 1.41), airbrush 2.96 / 4.19
(2.71 / 4.04), the 300 px airbrush 25.1 / 35.6 (23.3 / 34.0) and the 500 px eraser
17.6 / 23.3 ms (13.5 / 17.9).

That example's stroke is a quick wave, a raw point every 2 to 3 view pixels. A slow line has
more raw points in the stretch that is still settling, and that stretch is redrawn at every
sample (30.5 view pixels from a smoothing of 20 on), and a wide brush pays for each of its
points. The example's last part draws a slow line (a sample every 0.45 view pixels,
1600 × 1000 fitted, the default size of each brush unless one is given) and measures the
editor's part per sample once the line is longer than that stretch, p50 / p95, with the
averaging stabilizer and, in brackets, classic smoothing (the medians of three runs, which
agreed within 6 %):

| Brush | Smoothing 20 | Smoothing 100 |
|---|---|---|
| Ink pen | 0.04 / 0.04 ms (0.01 / 0.02) | 0.05 / 0.05 ms (0.02 / 0.02) |
| Pencil | 0.04 / 0.05 (0.01 / 0.01) | 0.05 / 0.05 (0.02 / 0.02) |
| Marker (24 px) | 0.07 / 0.08 (0.01 / 0.02) | 0.08 / 0.08 (0.03 / 0.03) |
| Airbrush | 0.21 / 0.26 (0.08 / 0.13) | 0.22 / 0.28 (0.11 / 0.18) |
| Marker 120 px | 0.26 / 0.27 (0.06 / 0.07) | 0.26 / 0.28 (0.08 / 0.09) |
| Airbrush 300 px | 0.90 / 1.07 (0.56 / 0.73) | 0.95 / 1.13 (0.63 / 0.78) |
| Eraser 500 px | 1.39 / 1.52 (0.44 / 0.51) | 1.43 / 1.54 (0.49 / 0.58) |

At 100 the averaging costs about what it costs at 20: its window and the stretch still
settling are those of 20, and the string ahead of it costs what it always did. When the
window still grew with the smoothing (to 40 px at 100, a stretch of 86.5 px still settling),
the same line at 100 took 0.12 / 0.13 ms for the ink pen, 0.21 / 0.22 for the marker,
0.66 / 0.70 for the 120 px marker and 3.22 / 3.41 ms for the 500 px eraser, and before the
Solid stamp skipped the span before and before the narrowed windows were kept (see
"Coverage", and "While the stroke is drawn" in "Pen-only navigation and the pen's feel")
0.16 / 0.17, 0.26 / 0.28, 1.15 / 1.34 and 12.7 / 13.9 ms: the 500 px eraser fell behind a
200 Hz pen (5 ms between samples). At 20, before those two changes, the line took
0.04 / 0.04 ms for the ink pen, 0.08 / 0.08 for the marker, 0.43 / 0.46 for the 120 px
marker and 4.86 / 5.75 for the 500 px eraser. Neither change moves a pixel or a point: the
scorecard, the handwriting harness and every test give what they gave.

**The pencil's passes** (engine 4, see "Pressure drives") cost the pencil a little: its spans
visit every pixel they cover instead of skipping those already at their strongest tone, and its
end stays in the tail 10 px instead of 7.5 at the default size. The same example in a release
build, the editor's part per pen sample p50 / p95, before and after (the medians of three runs
each, on a machine that was busy during two of them): the quick wave at 1600 × 1000
0.03 / 0.04 and 0.03 / 0.04 ms, at Retina 180 % 0.02 / 0.04 and 0.02 / 0.04, on the A4 page
0.04 / 0.05 and 0.05 / 0.07, turned 0.04 / 0.05 and 0.05 / 0.07; the slow line at smoothing
20 0.043 / 0.048 and 0.046 / 0.051 ms, at 100 0.049 / 0.055 and 0.054 / 0.061 ms. The frame
and its image did not move: in the quiet pair of runs 0.08 / 0.09 ms at 1600 × 1000 both
times, 0.67 / 0.96 and 0.66 / 0.95 ms at Retina 180 %; nor did any other brush.

The budget the design holds the editor to, 0.25 ms per sample at the 95th percentile, is for
the three pens (the ink pen, the pencil and the marker) at their default sizes, on the quick
wave and on the slow line at every smoothing. The airbrush, whose soft dabs cost more with
either stabilizer, and the brushes made much wider than their default are held only to
keeping up with the pen: well under the 5 ms between samples at 200 Hz. The rule itself, on
a slow line with a raw point every 0.4 px (the densest the minimum point distance allows at
100 %), took 0.02 ms a sample at the default smoothing before the narrowed windows were
kept (and 0.12 ms at 100 while the window still grew to 40 px).

**Tapered ends cost a wide brush more, the longer they are.** The start taper's length is at
most 30 % of the stroke, so until the stroke is 3⅓ times the taper long (8.3 brush sizes at
2.5, 26.7 at 8) the factors of its first segments still change as it grows. `refresh_live`
makes segments final strictly in order, so until then no segment is final: the whole stroke
is the provisional tail, drawn again at every sample, and the tiles keep no span of it. The
example's last part draws most of a circle, 1,200 samples 3 canvas pixels apart (smoothing
20, 1600 × 1000 fitted), and measures the editor's part per sample over samples 600 to 1,200
(1,800 to 3,600 px into the stroke), p50 / p95, in a release build (the first of three runs;
the other two agreed within 5 %):

| Brush | Not tapered | 1 size | 2.5 sizes | 8 sizes |
|---|---|---|---|---|
| Ink pen (default size) | 0.023 / 0.026 ms | 0.025 / 0.028 | 0.025 / 0.028 | 0.032 / 0.035 |
| Marker (24 px) | 0.035 / 0.037 | 0.054 / 0.057 | 0.060 / 0.064 | 0.120 / 0.128 |
| Marker 120 px | 0.127 / 0.138 | 0.329 / 0.340 | 0.513 / 0.544 | 4.51 / 5.94 |
| Airbrush 300 px | 0.77 / 1.47 | 3.52 / 3.77 | 4.96 / 12.9 | 13.1 / 16.0 |

The pens at their default sizes stay well inside their budget at every length. A tapered
brush made very wide does not keep up with a 200 Hz pen: the 120 px marker at 8 sizes passes
the 5 ms between samples at its 95th percentile (5.9 to 6.2 ms in the three runs), and the 300 px airbrush misses it from
2.5 sizes on (measured through the MCP server, a tapered 500 px eraser averaged 9.8 ms a
sample over 2,400 samples at 2.5 sizes and 22 ms at 8). The cost grows with the stroke until
its start settles; from then on the end taper, its whole length, stays in the tail. Letting
the middle settle would bound this: a point at least the taper's full length from both ends
has a factor of 1 whatever the stroke's length, so only the start taper's segments need
drawing again; but the walk (`raster::SpineWalker`) and the tiles' kept spans
(`LayerCache::live_fixed`) are a prefix of the stroke today, so that is a change of its own.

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
| `preview.png` | 406 KiB (356 KiB before area averaging: the averaged picture has more levels of grey) |
| Detail tiles of the Retina frame | 85 MiB (at most 160 MiB) |
| **Peak RSS of the test process (VmHWM)** | **≈277 MiB**, from a 3.7 MiB baseline (≈106 MB without the Retina frame); measured before the thumbnail and the zoomed-out view were area-averaged, which add no canvas-sized buffer (a few composited rows, a row of floats) |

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

## Stroke scorecard

What the engine makes of a real hand's strokes, in numbers. Run it before and after a change
to the pressure curve, the stabilizer, the minimum point distance or a brush law: the
difference between the two prints is what the change does to real strokes.
(`examples/handwriting.rs` measures a synthetic pen.)

**The sheet.** `tests/fixtures/real_strokes` (its
[README](tests/fixtures/real_strokes/README.md) says how it was recorded) holds 65 strokes of
one hand, 33 in pencil and 32 with the ink pen, 6,631 stored points: a sketch, three ink line
samples (a squiggle, a slow outline and a light arc: strokes 26, 27 and 28, counted from 0)
and handwriting whose strokes were turned and scattered, so no word can be read. The points
are stored points: steadied once already by the jitter filter at the default smoothing (they
were recorded before the averaging stabilizer), without timestamps. Beside the drawing lie
what the tests hold the two stabilizers to: `steady-reference.json`, the averaging rule's
output on every stroke from the prototype it was tuned as (`steady.py`, numpy), and
`classic-smoothing-000.json`, `-020`, `-060` and `-100`, what the engine stored for the sheet
at those smoothings before the averaging stabilizer.

**Running it.**

```text
cargo run --release -p gitaverse-ui-imagination --example stroke_score -- \
  [<drawing.json>] [--smoothing <0-100>] [--classic-smoothing] [--taper-length <1-8>] \
  [--firmness <0-1>] [--min-pressure <0-0.9>] [--top <0.3-1>] [--fit] [--zoom <0.05-32>] \
  [--out <folder>]
```

The example reads the sheet, or the `drawing.json` given (a `groups.json` beside it names each
stroke's group; the strokes of its `lines` group are the line samples). It feeds every
stroke's points to the editor again as pen input (`Editor::begin_stroke`, `extend_stroke`,
`end_stroke`; a sample every 5 ms; each stroke with its own brush, size, opacity, colour and
dynamics, always with the current engine; unrotated at 100 %, or at `--zoom`) with the
smoothing and the pressure curve of the flags (without them the app's defaults: smoothing 20
with the averaging stabilizer and the linear curve, firmness 0.5, no minimum and a top of
1). `--classic-smoothing` turns every brush's "Classic smoothing" on: the stabilizer as it
was before the averaging one. `--taper-length` makes the ends of every tapered stroke that many
brush sizes long (a multiple of 0.5; each stroke's own length without it, 2.5 on the sheet):
the stored strokes record it and `--out` draws them so, while every number stays as it is
(the taper is drawn, not stored in the points, and no measure reads it). `--fit` sets the firmness and
the top as "Fit to my hand" would for the hand that drew the drawing, in place of `--firmness`
and `--top` (`--min-pressure` still applies), and prints what it found in a `fit` line: how
many body pressures, their median and their 99.5th percentile, and the top, gamma and
firmness they give. It reads the drawing's stored pressures as the pen's own, which they are
when the drawing was drawn with the linear curve, as the sheet was (in a drawing made with
the averaging stabilizer they are the pen's pressures steadied along each stroke, which
moves the percentiles the fit reads very little). It prints every measure twice, for the
**input** and for what the engine **stored**, then how far the stored strokes are from the
input's. `--out` also writes the page as the input draws it and as the stored strokes draw it
(`input.png`, `stored.png`) and the stored strokes as a sheet of their own (`drawing.json`
with the input's `groups.json`), which the app opens, which compares line by line with
another run's (one stroke per line) and which the example reads again. Use a release build:
the editor draws the live stroke at every sample.

**The measures** (`tests/support/scorecard`: test support that the example includes with
`#[path]`, not part of the crate's API). A stroke's *body* is its points between 15 % and
85 % of its length, in strokes of more than 20 points. Percentiles are linear between ranks
and count points, so slow passages, which have more points per pixel, weigh more.

| Measure | What it is | The sheet as recorded |
|---|---|---|
| Ink pen body width | the width the ink pen's law draws (`BrushParams::radius`, before taper and tilt) over the ink strokes' bodies: its 10th percentile, median and 90th percentile, and p90 / p10, how much heavier the heavy passages are | 3.97, 4.94 and 5.52 px; 1.39 |
| Pencil ridge tone | the darkness the pencil's law gives a paper ridge (`BrushParams::tone`, before the stroke opacity) over the pencil strokes' bodies, and p90 − p10 | 0.506, 0.533 and 0.545; 0.039 |
| Body pressure | the stored pressure over the bodies of every stroke, of the ink strokes and of the pencil strokes | medians 0.71, 0.79 and 0.66 |
| Turning and tremor of a line sample | the path resampled every pixel of its length: the sizes of its turns added up, per 100 px; the part of that which is the shape's own (the size of the turns' sum); and the rest, the tremor, which is turning that goes back and forth | stroke 27, the slow outline: 385°, of it 17° the shape's own and 368° tremor (stroke 26: 874°, 68° and 805°; stroke 28: 180°, 68° and 112°) |
| Ink pen width shiver | the width less its own average along the line (a Gaussian of sigma 4 px), more than 8 px from both ends of ink strokes of more than 40 points and 20 px: its standard deviation and its largest value | 0.066 px and 0.66 px |
| Backward hooks | the editor's hook rule (`hooks`, step 4 of "Smoothing"), at 100 %: a tip that first runs back more than 0.3 px within 6 px of it, along the heading the stroke settles into, while the pressure still rises (at the end: already falls), within 10 points (50 ms at the sheet's 5 ms a point; stored points have no times). Strokes of at least 4 points and 12 px are judged, whatever the brush's size | 65 strokes judged: 20 start with a hook, 8 end with one |
| Shape, stored against input | the largest and the rms distance of the stored points from the input's path and of the input's points from the stored path; the stored bounding box's width and height over the input's (boxes of at least 8 px); how far each end moved | |
| Hand (`--fit`) | the pressures of every stroke's body, counted as the app counts a session's for "Fit to my hand" (`measures::hand`; a stroke of the eraser is left out, as there), and the curve `PressureCurve::fitted` gives for them. The app takes a body by samples, the scorecard by length (stored points have no times); on the sheet both give the same curve | 4,347 pressures, median 0.706, 99.5th percentile 1: a top of 1, a gamma of 1.99 (firmness 0.813) |

**What the engine does with the sheet today.** `tests/stroke_quality.rs` asserts each of
these: the numbers of points as they are, each measure within the bound its test holds it to
(the constants below, or a bound beside the figure in the test), and every comparison of the
two stabilizers as it is stated.

- At smoothing 0 with the linear curve the editor stores the pen's samples raw. From a zoom
  of 8 (`--smoothing 0 --zoom 8`), where the minimum point distance (0.4 view pixels) is at
  its floor of 0.05 canvas pixels, all 6,631 points come back and the drawing serializes to
  the fixture's own bytes. At 100 % 114 points are dropped, each closer than 0.4 px to the
  last stored point (a sample that close is kept only where the stroke turns by more than
  60°). The other 6,517 are the recorded points bit for bit, each stroke's first and last
  among them, except that a first point takes the pressure of a sample that rested within
  that distance of it (the press the pen moves off with; 3 strokes).
- At the defaults (smoothing 20 with the averaging stabilizer, 100 %) the editor cuts 18
  start hooks and 6 end hooks, of 1 to 7 points and at most 6 px each (the hooks below).
  Every stored point is within 0.75 + 1.2 px of the recorded path (the jitter filter's
  leash and the farthest the averaging moves a point; 0.54 px at most on the sheet) and
  every recorded point but the samples of the hooks cut within that and 0.4 px of the
  stored path (0.82 px at most). Each stroke starts on its first
  sample and ends within 0.05 px of its last (on it, for every stroke of the sheet), or,
  where a hook was cut, within the jitter filter's leash of the sample it was cut at
  (0.76 px at most). 6,423 points are stored: the 6,493 points classic smoothing stores at
  this smoothing less the 70 of the hooks, of which the averaging moves 3,965, by 0.41 px
  at most, and changes the pressure of 4,122, by 0.116 at most. What it stores for each
  stroke is its rule over the whole stroke of those points from the start's cut on,
  without the end's hook, to the bit, here and at every smoothing. (The example compares
  with the input, hooks and all: there the input's points lie up to 5.0 px off the stored
  path, the starts move by up to 5.0 px and the ends by up to 5.6 px, and box sides come
  back 0.926 to 1.003 of the input's.)
- Size. A cut hook takes its own extent away (up to 7.2 % of a side on the sheet). Less
  the hooks, a fast, sparse stroke loses a little where the jitter filter trails the pen at
  a turn: of the 118 bounding box sides of at least 8 px, 7 come back more than 2 %
  shorter, the worst by 4 % (stroke 63's width, 30.3 px as 29.1 px). That is the jitter
  filter, here for the second time, which both stabilizers share. The averaging itself
  leaves every stroke its size: against classic smoothing's strokes (less the hooks) the
  side that loses most keeps 0.9989 of its length, and the one that gains most has 1.0041
  of it (a fit rounds the top of an arc a little higher than its points; against the
  recorded sheet 20 sides come back longer, by 0.32 % at most).
- Tremor. The slow outline (stroke 27) keeps 0.31 of its tremor, 368° per 100 px as 115°:
  the averaging takes it to 209°, and the hook cut at its start the rest (the measure counts
  a hook's turn back and forth as tremor). The light arc (stroke 28) keeps 0.42, 112° as
  46°. The squiggle (stroke 26), a zigzag the hand meant, keeps 0.885 of its turning (874°
  as 773°; of its tremor 0.87). The jitter filter alone (classic smoothing at this
  smoothing) leaves 295°, 83° and 730° of tremor.
- The ink pen's width shiver falls from 0.066 px to 0.041 px rms (0.62 of it) and its
  largest value from 0.66 px to 0.38 px: the pressures are steadied along the stroke. With
  classic smoothing all of it stays.
- Hooks. The sheet as recorded has 20 strokes that start with a backward hook and 8 that end
  with one. Classic smoothing, which cuts none, leaves 18 and 6 of them (its jitter filter,
  which both modes share, takes two of each under the 0.3 px the rule asks for), and those
  are the very hooks the editor cuts at the defaults. Hooks are then left on 2 strokes, at
  their start, the most the design allows: strokes 9 and 13 each had a second, smaller hook
  behind the one cut (1.6 px behind 3.3 px, and 1.9 px behind 5.0 px). At smoothing 0 all
  20 and 8 stay. The sheet drawn as a 24 px marker stores the very points the pens store:
  the hooks cut and left are the same.
- Above 20 the string comes first, in both modes, and the averaging steadies what it gives,
  with the default's lengths. The string takes in most skids before the hook rule sees them,
  and the start's time limit turns away most of those left (the string reaches a point well
  after the pen did). At 60 classic smoothing leaves hooks on 7 strokes (start 13, 20, 30,
  49, 52 and 56, end 31): the editor cuts the start hooks of 13, 20 and 30 and the end hook
  of 31 (one point), and by the measure 4 strokes keep a hook (30 a second one behind the
  one cut, 49, 52 and 56, all at the start). At 100 classic smoothing leaves them on 4
  (start 37, 47 and 50, end 51): the editor cuts 51's end hook (one point) and the 3 start
  hooks stay. Against classic smoothing at the same smoothing, less those hooks (the engine
  before the averaging stabilizer, which `classic-smoothing-060.json` and `-100` hold):
  - the slow lines keep no more tremor: strokes 27 and 28 keep 63° and 12° per 100 px at 60
    (74° and 17° with classic smoothing) and 38° and 6.7° at 100 (40° and 7.5°);
  - the strokes keep the size the string gives them (box sides 0.9989 to 1.0025 of classic
    smoothing's at 60, 0.9960 to 1.0069 at 100; `BOX_SHRUNK_BY_AVERAGING`) and both ends,
    and no point lies more than 0.46 px (60) or 0.65 px (100) off classic smoothing's
    stroke;
  - the squiggle keeps 0.77 of the turning classic smoothing leaves it at 60 (350° of 456°)
    and 0.79 at 100 (266° of 338°; `SQUIGGLE_TURNING_KEPT_ABOVE_DEFAULT`). The string has
    already rounded its small turns, so they are no longer corners the averaging keeps,
    and it evens out what is left of them; the large turns stay as the string leaves them;
  - every stored point is within the leash, the string and the averaging's limit
    (0.75 + 5.7 + 1.2 px at 60, 0.75 + 16 + 1.2 px at 100) of the recorded path: 4.09 px
    and 12.04 px at most, as with classic smoothing, whose string trails the pen just as
    far. Classic smoothing stores 5,610 points at 60 and 4,106 at 100; the default the
    same less the 13 points of the 4 hooks cut at 60 (5,597) and the one of the hook cut
    at 100 (4,105).
- With the curve fitted to the sheet (`--fit`: a top of 1 and a firmness of 0.813, a gamma of
  1.99) the ink pen's line weight, its body width's p90 / p10, is 1.78 where the linear curve
  gives 1.36 (the 10th percentile goes from 4.05 to 2.86 px, the 90th from 5.52 to 5.09 px),
  the pencil's ridge tone range is 0.137 where the linear curve gives 0.039 (0.400 to 0.536
  where it was 0.506 to 0.545), and the median body pressure is stored as 0.50 where it was
  0.70. The curve changes the stored pressures and nothing else: the same 6,423 points at
  the same places, and the same hooks cut (the hook rule reads whether the pressure still
  rises; on the sheet the fitted curve, which keeps the pressures' order, answers as the
  linear one). It comes before the stabilizer: with classic smoothing each stored pressure is the curve
  applied to the pressure the linear curve stores, and the averaging stabilizer steadies
  those curved pressures.

The tests keep two kinds of numbers apart. The reference values of the recorded points
(`reference-metrics.json`, from an independent numpy implementation) describe the sheet: the
Rust measures agree with them to 1e-9 of each value, and to 1e-6 where a brush law is
evaluated (in `f32`, as the renderer does). What the engine stores is the engine's, and a
change to the engine may move it on purpose: `TREMOR_KEPT_AT_DEFAULTS`,
`SQUIGGLE_TURNING_KEPT`, `SQUIGGLE_TURNING_KEPT_ABOVE_DEFAULT`, `BOX_CHANGE_AT_DEFAULTS`,
`BOX_SHRUNK_BY_AVERAGING`, the two `SHIVER_…_KEPT_AT_DEFAULTS` and the hook counts in
`tests/stroke_quality.rs` are the bounds such a change tightens, and the counts of points
the averaging moves at the defaults are asserted as they are. `FITTED_INK_WEIGHT` and `FITTED_PENCIL_TONE_RANGE` are the least
line weight and pencil tone range the fitted curve must give the sheet. The two stabilizers
have references of their own: the averaging rule gives the prototype's output on every
recorded stroke (within a step of the stored grid: 13 of the 6,631 points are one step
off), and classic smoothing stores for the sheet, at a smoothing of 0, 20, 60 and 100,
exactly the positions, pressures and tilt the engine stored before the averaging
stabilizer.

**What it cannot tell.** The sheet is one hand with the pencil and the ink pen. It has no
timing: the samples are replayed 5 ms apart whatever the pen's speed was. Its points were
steadied once already, so the pen's raw noise is not in them, and the stored column shows a
second pass. Its pressures reached the app in 256 steps (98.7 % of them are multiples of
1/255 at their three decimals), so it does not show what the finer reading of "The pen's full
pressure" changes. And the percentiles count points, so dropping points moves them without any
change to the line: the ink width's 10th percentile reads 3.97 px for the input and 4.10 px
for the same strokes at smoothing 0 and 100 %. And the fitted curve's numbers are what the
recorded pen data draws with that curve, not what the hand would then draw: the sheet was
drawn while the hand saw the linear response, and with a firmer curve it will press
differently.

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
pure module `pressure::appkit`, unit-tested on every platform:

- a sample's `locationInWindow` (points from the bottom-left) is flipped with the content
  view's height, as GPUI does, and multiplied by the window's backing scale;
- the pressure is the tablet point's own while it agrees with `NSEvent`'s, and `NSEvent`'s
  otherwise, clamped to 0–1 (see "The pen's full pressure" below), and tilt is clamped to
  -1–1 with y negated, so positive y leans towards the user as on X11. Tilt is written only
  once the pen has reported a non-zero tilt since it came near the tablet;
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

**The pen's full pressure (macOS).** A pen's sample carries two pressures. It arrives as a
mouse event with the tablet-point subtype, and for such an event `NSEvent`'s `pressure` answers
with the mouse event's pressure whenever that is not 0. macOS keeps that one in 8 bits
(`NXEventData.mouse.pressure`, 0 to 255): 256 steps, whatever the pen sends. The tablet point's
own pressure has 16 bits (`NXTabletPointData.pressure`, 0 to 65535) and is the double field
`kCGTabletEventPointPressure` (19) of the event's `CGEvent`. The monitor copies both
(`PointEvent::pressure` and `PointEvent::tablet_pressure`, read through objc2-core-graphics
without unsafe code), and the pure `gitaverse_ui_macos_pen::pen_pressure` chooses
(`pressure_choice` says which, as a `PressureChoice`):

- **the tablet point's own** while it is the same press as `NSEvent`'s, read finer: the two
  are at most one step of the 8-bit one apart (`MOUSE_PRESSURE_STEP`, 1/255, 0.0039), or
  `NSEvent` has none to hold against it (`PressureChoice::Tablet`). macOS truncates the
  mouse pressure to its 8 bits (0.654321 is kept as 166/255), which leaves the finer reading
  of the same press up to a step above; a driver that rounds, or works both out from the
  pen's 12 bits, stays within a step either way;
- **`NSEvent`'s** when the tablet point carries none: it reads 0 for a hovering pen and for a
  driver that fills only the mouse pressure, and there is none without a `CGEvent`
  (`PressureChoice::Event`);
- **`NSEvent`'s** too when the two are farther apart (`PressureChoice::Apart`): the tablet
  point is then not a finer reading of the press the app has always drawn with, but another
  pressure (a driver that shapes the two differently; a curve applied to only one of them
  would do it). The sample is counted (`pressure::appkit::PRESSURES_APART`): the status line's
  tally names it (`1520 pen, 12 with pressures apart`) and its row of the pen trace ends its
  subtype with `apart`.

So wherever `NSEvent` has a pressure, the pen's is within one 8-bit step of it: reading the
tablet point can make a pen's pressure finer, and never changes how a pen responds, whatever
a driver sends. A stroke of samples that are apart is drawn exactly as before the tablet
point was read, and "Last stroke" says `in 256 steps only`.

Until the tablet point was read, a pen's pressure on macOS came in those 256 steps (only a
touch lighter than 1/255 did not, because `NSEvent` then answers with the tablet point's
pressure itself): the sheet of "Stroke scorecard" was drawn then, and 98.7 % of its 6,631
stored pressures are multiples of 1/255 (at the three decimals a stroke stores).

The pressure curve is applied to the reading used, and a stored point then keeps its pressure
in steps of 0.001 ("Storage format"), so a stroke can hold 1,001 pressure levels where it held
256. What the reading changes most is the lightest touch under a soft curve: with the curve at
its softest (a gamma of 1/3), the first of 256 steps already maps to 16 % of the range, the
first of 65,536 to 2.5 % (the first level of a pen with 4,096 levels to 6 %).

The reader is tested on macOS without a pen (`cargo test -p gitaverse-ui-macos-pen`): its
tests build `CGEvent`s as a tablet driver does (a mouse event with the tablet-point subtype
and both pressures set; nothing is posted to the system) and read them back as `NSEvent`s,
one test at a time (AppKit's making of an `NSEvent` is not safe on several threads at once).
With both set to one press (42,880 of 65,535), `NSEvent` answers 166/255, the reader reads
42,880/65,535 and that is the pen's pressure. With the two set apart (the tablet point at
0.123456, the mouse pressure at 0.654321), `NSEvent` answers 166/255, the reader reads
8090/65535, and the pen's pressure stays `NSEvent`'s. What those tests cannot show is what a
tablet's driver puts into the tablet point: that is seen with a pen, in the Pen popover's
"Last stroke" line, in the status line's tally and in the pen trace ("Diagnostics" below).

**Fallback: `VelocityPressure`.** Without a tablet (on macOS: with no pen near it), and on
Wayland and Windows, pressure is simulated from pointer speed: slow is heavy, fast is light,
and each stroke starts with a short taper. The editor's top bar shows which source is in use.

**Real pressure on Wayland and Windows needs a GPUI patch.** GPUI would have to forward
`zwp_tablet_tool_v2` pressure and tilt (Wayland) or `WM_POINTER` / `POINTER_PEN_INFO`
(Windows).

**Status:** the X11 side channel is implemented and its decoding is unit-tested. Under
`xvfb-run`, `--example sketch -- <dir> --new` connects, queries XI 2 and selects events on
GPUI's window, then reports "no tablet found" and simulates pressure. It has not been tried
with a real tablet, because none was attached during development. The macOS source has drawn
real strokes: the sheet of "Stroke scorecard" was drawn through it with a Wacom One 14
(pressure in every stroke, tilt in all but two). Its reader is tested on macOS on synthetic
events and its conversion on every platform. Not yet confirmed with a pen: that the tablet's
driver fills the tablet point with finer pressures than the mouse event's 256 steps, and
with the same press (the strokes of that sheet were read before the tablet point was; "Last
stroke" says after each stroke which it is, and the status line counts the samples whose two
pressures were apart, which then draw as before), the tilt direction, and whether every
Wacom driver sends the proximity events (the plan below).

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
- **Last stroke** (`pen-last-stroke`, `view::pen::last_stroke_text`): `Last stroke: 142 events in 0.71 s (200 a second): 138 pen, 4 filled, 0 simulated; pressure 0.08–0.86 before the curve, in fine steps` (`pressure::diag::StrokeStats`, reset by `PenInput::begin_stroke`, timed by the events' own clock: `StrokeStats::duration`, and `rate` while the pen moved, pauses over 50 ms left out), with a sparkline of the stroke's pressures (`pen-last-stroke-sparkline`; dots mark filled and simulated values). The line ends with how the pen's pressures were stepped (`StrokeStats::pressure_steps`, `view::pen::steps_text`). The pressures a tablet sample gave are held against the 256-step grid, the multiples of 1/255 that an 8-bit reading gives (within `diag::GRID_TOLERANCE`, 0.00006; no pressure and full pressure are on every grid and are left out, and so are filled and simulated events). `, in fine steps`: at least half of them lie between the steps (97 % of a 16-bit reading's levels do). `, in 256 steps only`: all of them lie on the grid, on at least four different steps (`diag::MIN_LEVELS`). Nothing: the stroke cannot tell, with fewer than 8 such pressures (`diag::MIN_GRADED`: a tap, a mouse), one pressure held all along, or a few fine values among a majority on the grid. On macOS `in 256 steps only` means the tablet point carried nothing finer than the mouse event's pressure, or another pressure than it (the tally then counts the stroke's samples `with pressures apart`); on X11, a tablet whose pressure valuator has 256 values. The status line ends with the source's event tally (`SourceDiag::event_tally`, for example `events seen: 1520 pen, 3 mouse, 2 proximity`; on macOS `for other windows` counts tablet samples whose window number is not the view's, `TabletEvent::OtherWindow`, and `with pressures apart`, right after the pen events it is a part of, counts the pen samples whose two pressures were more than 1/255 apart, so that `NSEvent`'s was used: none with a driver that sends one press twice). `view::pen::pressure_hint(stats, tablet_seen, curve)` shows the first hint that applies, the first three only for a stroke begun with a pen near (`StrokeStats::pen_near`; on X11, with a tablet plugged in): no pressure (every event of the stroke simulated after a pen was seen in this session, `PressureSource::tablet_seen`); "Pressure barely changed. Check the Wacom driver and its Tip Feel" (a simulated event or a range under 0.15); few events (under 100 a second over at least 0.25 s and 20 events); a minimum width of 25 % or more. That line is the decisive check: it tells a pen that sends no pressure, or too few events, from a brush response or a stale setting.
- **`GITAVERSE_PEN_TRACE=<file.csv>`** (`pen_trace`): one row per tablet event (the macOS monitor
  or the X11 channel, source `monitor`) and per pointer event of a stroke (`gpui`), with columns
  `t,source,type,subtype,x,y,scale,pressure,matched,used,tablet,nsevent` (`matched` is `hit`,
  `nearest` or `miss`). Pressures are written with six decimals, so each of a tablet point's
  65,536 levels is written differently (a level is 0.000015, a 256-step one 0.003922).
  `pressure` is the pen's pressure as the pipeline takes it. The last two columns are filled on
  the rows of a macOS tablet point only (`monitor,point`), with the two pressures the event
  carried, as read: `tablet`, the tablet point's own (empty when the event had no `CGEvent`),
  and `nsevent`, `NSEvent`'s. They show what a driver sends: `tablet` between the multiples of
  1/255 is a fine reading; `tablet` at 0 while `nsevent` is not is a driver that fills only the
  mouse pressure; and the two apart by more than 1/255 are a driver that shapes them
  differently: on such a row `pressure` is `nsevent`, and the subtype (the device and the pen's
  end, `7 tip`) ends with `apart`. Traces written before these two columns have ten columns and four decimals;
  `pen_trace::read_csv` reads both forms, also in one file (appending to an older trace writes
  the new header line before the new rows).
  `cargo run -p gitaverse-ui-imagination --example pen_replay -- <trace.csv> <outdir>`
  feeds a trace through `PenInput` and the editor and writes the pencil strokes as a PNG with each
  stroke's counts and steps (`-- --synthetic <outdir>` replays a built-in trace, kept in the
  ten-column form).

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
   own curve stacks on it. Put Tip Feel at its middle (the default) and press the Pen
   popover's Reset (the linear curve over the pen's whole range, no minimum width; moving Soft
   … firm to Linear by hand leaves a fitted top in place). On X11, `xsetwacom get "<stylus>" PressureCurve`
   should print `0 0 100 100` and `echo $XDG_SESSION_TYPE` should print `x11`.
3. **Readout:** the status names the tablet; on the test strip a light press reads about
   0.05–0.15 and a firm one reaches 0.9–1.0 with the pen held still.
4. **Last stroke:** after writing a word it shows 0 simulated, a few filled at most, a range wider than 0.3 and at least 120 events a second, and it ends with `in fine steps`.
5. **Otherwise:** run with `GITAVERSE_PEN_TRACE=~/pen.csv`, draw three strokes and keep the CSV. With `in 256 steps only` on macOS, its `tablet` and `nsevent` columns show which of the two pressures the driver fills, and rows marked `apart` (the status line counts them, `with pressures apart`) that it fills them with different pressures.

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
   **Fit to my hand:** press Reset, restart the app and open Pen before drawing: the button
   (beside Reset) is greyed and the line above it says to draw a few words with the pen first. Write a few
   words and open Pen again: it says Ready. Press the button: Soft … firm moves (toward firm
   for a hand that presses hard), the preview's curve changes and the line says Fitted; if
   you never press as hard as the pen can sense, a line says where full pressure now lies.
   Write the same words again: heavy and light passages differ more than before. Draw a
   stroke with the mouse: the count in the line does not grow. Nor does it for a stroke of
   the eraser (E), for one drawn with the pen's eraser end, or for one cancelled with Escape
   before the pen lifts. Restart: the curve is kept and the button is greyed again. Reset:
   Linear, and the line about full pressure goes.
   **In a small window:** make the window as small as it goes and open Pen: the popover ends
   inside the canvas, "Fit to my hand" and Reset show at its foot, and the part above them
   scrolls with the wheel or two fingers. Hover with the pen over the popover's right edge:
   report whether a scrollbar shows there that the pen can drag (it does not while macOS
   shows scroll bars only when scrolling).
9. **Smoothing and dynamics.** Smoothing 0: a quick wobbly line keeps its wobble. 20 (the
   default): draw a long line slowly: it comes out steadier than the hand drew it, the last
   bit behind the pen settles as the pen moves on, and nothing changes when you lift; small
   handwriting keeps its size, its corners and the tips of its letters. With the ink pen,
   land, skid back a pixel or two and draw on: the start comes out without a spur. Draw a
   line, skid back a little as you lift: the skid shows until the pen lifts, then goes; rest
   the pen at the end of a line for a moment, then skid as you lift: the skid goes too. Draw
   a tick with a short leg of 12 px or more, or take your time over a shorter one: it
   stays (a quick tick with a leg of a few pixels loses most of it, as a skid would). 80:
   slow lines are
   steadier still: the line trails behind the pen, rounds corners, and still ends under the
   pen when you lift. With the "Classic smoothing" chip on (its tooltip: "The
   stabilizer as it was: no steadying behind the pen, no tips cut"), at 20: the line is a
   little less steady, the width of an ink line shivers as the pressure does, and a skid at
   either end stays; at 80 it trails the pen as before. Pencil
   with Tilt shading: lean the pen: the stroke broadens and softens. Ink pen: strokes start and
   end thin; move the **Taper length** slider under **Tapered ends** to 8 and draw a long
   stroke (a long, thin entry), to 1 (a short, blunt one) and write a small letter with each
   (it keeps its body); the strokes drawn before keep their length, and turning the chip off
   hides the slider. Marker with Pressure drives Opacity: crossing the stroke over itself does not
   darken it.
10. **Hover outline.** Hover over the canvas: a circle the size of the brush at this zoom
    follows the pen (a crosshair when it is tiny); zooming changes its size.
11. **Trackpad (macOS).** Pinch zooms around the fingers, two fingers pan, ⌘ + scroll zooms.
12. **Presets.** Set the pencil to size 10, smoothing 60, pressure drives opacity; choose the
    marker, then the pencil: its settings come back, also in another drawing and after a
    restart.
13. **Zoomed out.** Write a few words with the pencil on an A4 drawing and press F (on a
    1920 × 1080 screen of scale 1 that is about 29 %), then zoom out to 25 % and to 43 %: the
    words are continuous lines of even tone, not dots, and pan and zoom stay smooth. Write
    another word while zoomed out: it is as even while it is drawn as after the pen lifts. Turn
    the canvas a little: still continuous. Go back to the gallery: the drawing's card shows
    the words as continuous lines too, also when the drawing was left on its second page.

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
4. **The pressure comes in fine steps.** Open Pen after the slow stroke of step 3: "Last
   stroke" ends with `in fine steps`, and the status line's `events seen` names no events
   `with pressures apart`. If it ends with `in 256 steps only`, the driver put nothing finer
   into the tablet point than into the mouse event, or another pressure: start the app with
   `GITAVERSE_PEN_TRACE=~/pen.csv`, draw the stroke again and report the trace (its `tablet` and
   `nsevent` columns hold both pressures of every sample). Where the two columns differ by
   more than 0.0040 (1/255) the driver shapes the two pressures differently: the row's
   subtype ends with `apart`, the status line counts it (`with pressures apart`), and the
   app drew with `nsevent`, as it did before it read the tablet point. Report it: the pen
   then draws as before, in 256 steps, and reading it finer needs to know which of the two
   pressures is the one the driver means.
5. **Tilt is read.** Hold the pen straight and then tilted left, right, towards you and away
   from you while drawing. The status shows `tilt x y`: x is negative to the left and
   positive to the right; y should be positive towards you. If y has the opposite sign, report
   it. Save (Ctrl+S): the stroke's points in `.imagination/<drawing>/drawing.json` have five
   values, `[x, y, pressure, tilt_x, tilt_y]`.
6. **Eraser end.** Choose the marker (M), then turn the pen round and bring the eraser end
   near the tablet. The rail switches to the eraser and the status says `eraser end`. Rub over
   a stroke: it is erased, and the eraser follows the pressure. Turn the pen back: the marker
   is selected again. Then try it with the eyedropper (I) chosen. After turning back, I is
   selected and B still returns to the last brush.
7. **Kept choice.** With the eraser end near, click the pencil in the rail. Turn the pen back:
   the pencil stays.
8. **Mouse and trackpad still work.** Put the pen away and draw with a mouse or the trackpad.
   Strokes appear, and the status goes back to "no pen near the tablet; simulated from speed".
   Slow strokes are thicker than fast ones. Pan (Space+drag), zoom and the eyedropper work as
   before.
9. **Retina and window size.** Repeat step 3 on a Retina display and on an external non-Retina
   display, and after resizing the window. The stroke stays under the pen tip, and the
   pressure is applied: the status shows a pressure value, not "no pen sample yet".
10. **Clean close.** Close the Imagination tab and open it again, then draw with the pen. The
   app does not crash and pressure still works, so the monitor was removed and installed
   again.
