# Imagination

Imagination is a sketchbook for each repository (feature F-194, a Rust addition). You draw with a pen or a mouse and keep the drawings next to the code, grouped into ideas. The drawings live in a hidden `.imagination/` folder at the repository root. That folder is **committed with the code**: Gitaverse never adds it to an ignore or exclude file, and its format is written to read well in a diff.

The crate is `gitaverse-ui-imagination`; its [README](../../crates/gitaverse-ui-imagination/README.md) covers rendering, memory and pen pressure in depth.

## Opening it

Imagination opens in its own tab, titled `<repository> · Imagination`, from:

- the **Imagination** button on the repository tab's toolbar;
- **Open Imagination** in the command palette (Ctrl+P);
- **Ctrl+Shift+D** on a repository tab (Ctrl+Shift+I is taken by GPUI Kit's element inspector).

Each repository has one Imagination tab: opening it again switches to the tab that is already open. The tab is tied to the repository's folder, not to its session, so repository actions (commit, undo, staging keys) never act from it. The demo repository's sketchbook is kept in memory, with two sample drawings, and is never written to disk.

## Keys

The canvas keys act only while the Imagination tab has keyboard focus (clicking the canvas or switching to the tab gives it focus). On an Imagination tab the window keeps only its window-wide shortcuts: the palette, the shortcut sheet (Ctrl+/, which lists the canvas keys in an "Imagination" group), switching, opening and closing tabs.

| Key | Action |
|---|---|
| B | Brush; press again to cycle pencil, ink, marker, airbrush |
| P / N / M / A / E | Pencil / ink pen / marker / airbrush / eraser |
| I, or hold Alt | Eyedropper |
| G | Paint bucket (fill) |
| H | History of the drawing |
| Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y | Undo / redo |
| [ / ] | Smaller / larger brush |
| V / Z / R | Hand / zoom / rotate tool; press again to go back to the tool before |
| Space+drag / Shift+Space+drag | Pan / rotate |
| F or Ctrl+0, 1, 0 | Fit; 100 %; reset the rotation |
| Y | Symmetry ruler |
| Ctrl+Shift+N | New layer |
| Ctrl+S | Save now |
| Esc | Cancel the current stroke, or go back to the gallery (saving first) |

The map is `gitaverse_ui_model::keyboard::imagination` (rust-coding-standards.md §15.3).

## Drawing with only a pen

Everything works with a pen alone (a Wacom or another tablet), with no keyboard or mouse:

| With the pen | Does |
|---|---|
| **Hand** (rail) + drag | Pan |
| **Zoom** (rail) + tap | Zoom in around the tap (out with Alt, or with "Tap zooms out" in the side panel) |
| **Zoom** + drag | Up or right zooms in, down or left zooms out, around where you started |
| Double-tap the zoom tool | Fit the drawing to the screen |
| **Rotate** (rail) + drag | Turn the canvas; it rests on 0°, 90°, 180° and 270°; Shift: 15° steps |
| **Rotate** + tap, or "0°" in the top bar | Back to 0° |
| Press a navigation tool and drag onto the canvas | Use it until the pen lifts, then the previous tool is back |
| Tap the navigation tool again, or "Back to …" | The tool you drew with |
| **Puck** (bottom-right corner) | Centre: pan · top or bottom of the ring: zoom · left or right: twist to rotate · Fit, 100% |
| Lower barrel button + drag (hovering or touching) | Pan |
| Upper barrel button + drag | Zoom around where you pressed |
| Back / forward buttons | Undo / redo |
| Trackpad pinch · two fingers · Ctrl/⌘ + scroll · wheel | Zoom · pan · zoom · zoom (Shift: rotate) |
| Tap with a brush | A round dot |

The puck can be hidden from **View** in the top bar. The zoom percentage in the top bar opens
Fit, 50 %, 100 % and 200 %. What the barrel buttons send depends on the tablet driver: by
default on Linux the lower one is the middle button and the upper one the right button; on
macOS the Wacom control panel decides.

**Pen** in the top bar sets the pen pressure for every brush: from soft (a light touch already
draws wide and dark) to firm, and a minimum width, with a preview. Each brush has, in the side
panel, its size and opacity, **Smoothing** (0 draws exactly what the pen did; higher values
trail behind the pen for steadier lines, and the line still ends under the pen), what
**pressure drives** (size, opacity or both), **Tilt shading** (the pencil's default: a leaning
pen draws broader and softer) and **Tapered ends** (the ink pen's default). The marker never
darkens where a stroke crosses itself. These settings, the pressure curve and the puck are kept
in the app settings (`ui.imagination`) and come back in every drawing; switching brushes brings
back each brush's own. Over the canvas a circle shows the brush's size at the current zoom.

## The `.imagination/` folder

```text
.imagination/
  <drawing>/drawing.json        vector data
  <drawing>/preview.png         thumbnail, 512 px on the long side, RGB
  <idea>/idea.json              marks an idea folder and keeps it in git when empty
  <idea>/<drawing>/...          drawings grouped in an idea (one level)
```

- **Names.** A folder's name is the drawing's or idea's name, so renaming a drawing is a folder rename that git records as a pure rename. Names are checked so they work on Linux, macOS and Windows. Folders whose name starts with a dot are ignored.
- **`drawing.json`.** `format` (`"gitaverse-imagination-drawing"`), `version` (1), `width`, `height`, `background` (`#rrggbb`) and `layers`, bottom first. A layer has `name`, `visible`, `opacity` and `strokes`; a stroke has `brush` (`pencil`, `ink`, `marker`, `airbrush` or `eraser`), `color`, `size`, `opacity`, an optional `dynamics` and `points`, each point `[x, y, pressure]` or `[x, y, pressure, tilt_x, tilt_y]`.
- **Dynamics.** `"dynamics": "both+tilt"` records what pressure drove (`size`, `opacity` or `both`) and whether tilt shaded the stroke. It is written only when it differs from the brush's classic response (pencil: both; airbrush: opacity; the others: size; no tilt), so older files read and look exactly as before. The format `version` stays 1: an older Gitaverse ignores the key and draws the stroke with the classic response (and drops the key if it saves); the points are kept.
- **Deterministic.** Keys in a fixed order, two-space indentation, one stroke per line, coordinates rounded to 2 decimals and pressure, tilt and opacity to 3. Saving twice, or loading and saving again, gives the same bytes.
- **Versions.** A file with a newer `version` is not opened, and a save never replaces a newer file.
- **Erasing** stores ordinary strokes drawn with `destination-out`, so it is vector data too and can be undone.
- **Fills.** A paint-bucket fill is a line of the same `strokes` array, in drawing order, with a `fill` key (its colour) instead of `brush`. It stores the pixels it painted as run lengths over their bounding box, plus how it was made (the clicked pixel, the tolerance, and whether it sampled the layer or every layer):

  ```json
  {"fill": "#e8b04a", "opacity": 1, "seed": [120, 340], "tolerance": 0.2, "sample": "layer", "region": [96, 300, 64, 80], "runs": [0, 40, 24, 40, 24, 4952]}
  ```

  `region` is `[x, y, width, height]`. `runs` alternates between pixels left alone and pixels painted, row by row across the region, starting with pixels left alone; a final run of pixels left alone is not written. A fill of a whole 2560 × 1600 canvas is `"runs": [0, 4096000]`. Fills did not change the format `version` (1): a Gitaverse without fills refuses such a file instead of misreading it, so it never saves over it.

## Paint bucket

The paint bucket (G, or its button in the tool rail) fills the area around the clicked point on the active layer with the colour. In the side panel:

- **Tolerance** (default 20%): how far a colour may be from the clicked one and still be filled. It compares the four channels, alpha included.
- **Opacity** of the fill.
- **Sample**: *Layer* fills by the active layer's own pixels (an outline drawn on the layer holds the fill; the empty parts of the layer are all one colour), *All layers* by the visible layers composited (an outline on a lower layer holds a fill on an empty layer above).

A line's anti-aliased edge is neither the paper's colour nor the line's, so the fill grows one pixel into the pixels it stopped at and tucks under the edge: no pale halo stays between the fill and the line. A fill is one undo step. A fill of a whole 2560 × 1600 canvas works on two bit masks of 500 KiB, takes milliseconds in a release build and is stored as two numbers.

## Export PNG

**Export PNG** in the editor's top bar opens its options: **1×** or **2×** the canvas size and **Transparent background** (leave the paper out). **Export…** asks where to save with the platform's save dialog, starting in the repository folder, and writes the visible layers flattened. At 2× the strokes are drawn again at twice the size, so they stay sharp. The demo's exports go to disk too, although its sketchbook is in memory.

## History

The drawings are committed with the code, so git has their history. **History** in the editor's top bar (or H) opens the History panel in place of the brush and layer panel:

- **The versions.** Each commit that changed the drawing's `drawing.json`, newest first, with its summary, author, date (UTC) and a thumbnail drawn from that version. The list follows renames, so a drawing renamed or moved into an idea keeps its history. A **Working copy** entry comes first when the drawing has uncommitted changes (or unsaved edits).
- **Compare.** Choosing a version compares it with the one before it; the radio button beside another version compares against that one instead. The canvas shows the newer version dimmed, strokes only in the older one as red ghosts, and strokes only in the newer one at full strength over a green halo. Above the picture: a summary ("3 strokes added · 1 stroke removed · 1 layer change") and the layer changes (added, removed, renamed, opacity or visibility changed). Strokes are matched by their line in `drawing.json`: the format is deterministic, so a stroke that did not change has the same line. **Show drawing** (or Esc) goes back to the canvas.
- **Restore this version** makes the chosen version the current drawing. It is one edit: Ctrl+Z undoes it, and it is saved like any other edit, as an uncommitted change to commit or discard as usual.

In the gallery, each card says how many commits changed the drawing ("Changed in 4 commits", or "Not committed yet"), and a drawing with uncommitted changes has an **Uncommitted** badge.

The demo repository's sketchbook has a made-up history in memory: "Lanes and stars" was sketched loose, given stars, moved into the "Universe" idea and given brighter stars and a third lane; "Moon base" has two commits and uncommitted changes.

## Drawings in the diff pane

When a commit or the working copy changes a drawing (`.imagination/**/drawing.json`), the diff pane shows the two versions side by side as pictures (the commit's parent and the commit, or HEAD and the working copy) with **Open in Imagination**, which opens the repository's Imagination tab with that drawing in the editor. **Raw diff** in the pane's header switches to the JSON text and back. A changed PNG image, such as a drawing's `preview.png`, shows as its two pictures too, instead of "Binary file". The working copy's side of a staged file is the file on disk (the index is not read).

## Saving

Edits are saved a moment (1.5 s) after the last change, when going back to the gallery, with Ctrl+S, when the tab closes and when the app quits. Every write goes to a hidden temporary sibling that is then renamed over the file, so a reader never sees a half-written file.

## How the files are reached

The view crate does no file I/O of its own. It reads and writes through `gitaverse_ui_model::imagination::ImaginationFs`, a view-model contract like `GitBridge`:

- `gitaverse-ui-repo`'s `PortImaginationFs` implements it over `gitaverse_ports::FileSystemPort`, the OS adapter of `gitaverse-adapter-os` (atomic writes, retries of transient errors, long paths on Windows);
- `gitaverse-desktop` builds that implementation once and injects it into each Imagination tab of a real repository;
- `MemoryImaginationFs` keeps the demo's sketchbook and the view tests' folders in memory.

Every operation is awaited in a task; nothing blocks the window's thread.

The history goes through `gitaverse_ui_model::imagination::ImaginationGit`, bound to one repository:

- `BridgeImaginationGit` answers it through the `GitBridge` (`path_history`, `read_at`, `uncommitted_paths`): `gitaverse-ui-repo`'s `RepoBridge` uses the core's `history.file` (`git log --follow`), `blob.read` and `status.get`, in the core's session of the repository's worktree (an Imagination tab has a path but no session, so the bridge asks `repos.open`, which answers the open session);
- `MemoryImaginationGit` keeps the demo's history and the view tests' in memory.

The diff pane reads both sides of a pictured file through `GitBridge::file_versions` and draws a drawing with the `DrawingRenderer` that `gitaverse-desktop` injects (Imagination's own renderer; the diff crate does not depend on Imagination's).

## Pen pressure

On X11, pressure and tilt come from an XInput2 side channel on the app's own window (a second X connection that only reads tablet valuators).

On macOS, they come from the pen's own events: the app watches its window's tablet events with an `NSEvent` local monitor and passes every event on unchanged ([ADR-0008](../management/decisions/0008-macos-pen-unsafe-exception.md)). It also notices when the pen comes near the tablet and leaves it. While the pen's eraser end is near the tablet, the editor uses the eraser, and the tool you had comes back when you turn the pen round.

Without a tablet (on macOS, with no pen near it), without XInput2, and on Wayland and Windows, pressure is simulated from the pointer's speed. Mouse and trackpad drawing work the same everywhere. The editor's top bar says which source is in use, for example `Pen pressure: macOS tablet, pen tip, pressure 0.42, tilt 0.10 -0.25`. Real pressure on Wayland and Windows needs a GPUI change. The crate README has the details and a manual test for macOS with a Wacom tablet.
