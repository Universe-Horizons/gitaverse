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
| Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y | Undo / redo |
| [ / ] | Smaller / larger brush |
| Space+drag / Shift+Space+drag | Pan / rotate |
| F or Ctrl+0, 0 | Fit; reset the rotation |
| Y | Symmetry ruler |
| Ctrl+Shift+N | New layer |
| Ctrl+S | Save now |
| Esc | Cancel the current stroke, or go back to the gallery (saving first) |

The map is `gitaverse_ui_model::keyboard::imagination` (rust-coding-standards.md §15.3).

## The `.imagination/` folder

```text
.imagination/
  <drawing>/drawing.json        vector data
  <drawing>/preview.png         thumbnail, 512 px on the long side, RGB
  <idea>/idea.json              marks an idea folder and keeps it in git when empty
  <idea>/<drawing>/...          drawings grouped in an idea (one level)
```

- **Names.** A folder's name is the drawing's or idea's name, so renaming a drawing is a folder rename that git records as a pure rename. Names are checked so they work on Linux, macOS and Windows. Folders whose name starts with a dot are ignored.
- **`drawing.json`.** `format` (`"gitaverse-imagination-drawing"`), `version` (1), `width`, `height`, `background` (`#rrggbb`) and `layers`, bottom first. A layer has `name`, `visible`, `opacity` and `strokes`; a stroke has `brush` (`pencil`, `ink`, `marker`, `airbrush` or `eraser`), `color`, `size`, `opacity` and `points`, each point `[x, y, pressure]` or `[x, y, pressure, tilt_x, tilt_y]`.
- **Deterministic.** Keys in a fixed order, two-space indentation, one stroke per line, coordinates rounded to 2 decimals and pressure, tilt and opacity to 3. Saving twice, or loading and saving again, gives the same bytes.
- **Versions.** A file with a newer `version` is not opened, and a save never replaces a newer file.
- **Erasing** stores ordinary strokes drawn with `destination-out`, so it is vector data too and can be undone.

## Saving

Edits are saved a moment (1.5 s) after the last change, when going back to the gallery, with Ctrl+S, when the tab closes and when the app quits. Every write goes to a hidden temporary sibling that is then renamed over the file, so a reader never sees a half-written file.

## How the files are reached

The view crate does no file I/O of its own. It reads and writes through `gitaverse_ui_model::imagination::ImaginationFs`, a view-model contract like `GitBridge`:

- `gitaverse-ui-repo`'s `PortImaginationFs` implements it over `gitaverse_ports::FileSystemPort`, the OS adapter of `gitaverse-adapter-os` (atomic writes, retries of transient errors, long paths on Windows);
- `gitaverse-desktop` builds that implementation once and injects it into each Imagination tab of a real repository;
- `MemoryImaginationFs` keeps the demo's sketchbook and the view tests' folders in memory.

Every operation is awaited in a task; nothing blocks the window's thread.

## Pen pressure

On X11, pressure and tilt come from an XInput2 side channel on the app's own window (a second X connection that only reads tablet valuators). Without a tablet, without XInput2, on Wayland, macOS and Windows, pressure is simulated from the pointer's speed, and the editor's top bar says which source is in use. Real pressure on those platforms needs a GPUI change; see the crate README.
