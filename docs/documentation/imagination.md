# Imagination

Imagination is a sketchbook for each repository (feature F-194, a Rust addition). You draw with a pen or a mouse and keep the drawings next to the code, grouped into ideas. The drawings live in a hidden `.imagination/` folder at the repository root. That folder is **committed with the code**: Gitaverse never adds it to an ignore or exclude file, and its format is written to read well in a diff.

The crate is `gitaverse-ui-imagination`; its [README](../../crates/gitaverse-ui-imagination/README.md) covers rendering, memory and pen pressure in depth.

## Opening it

Imagination opens in its own tab, titled `<repository> · Imagination`, from:

- the **Imagination** button on the repository tab's toolbar;
- **Open Imagination** in the command palette (Ctrl+P);
- **Ctrl+Shift+D** on a repository tab (Ctrl+Shift+I is taken by GPUI Kit's element inspector).

It also opens from a **folder without git** (a folder tab, see [desktop-ui.md](desktop-ui.md#folders-without-git)): the folder home's **Open sketchbook** card or the toolbar's **Imagination**. Gallery, editor, pages, layers, export and the pen work the same there and save to `<folder>/.imagination/`, exactly as in a repository, so nothing moves when the folder becomes one. Only the history needs git: see [History](#history).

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
| PgUp / PgDn | Previous / next page |
| Home / End | First / last page |
| Ctrl+Enter | New page after the current one |
| Ctrl+Shift+P | Open or close the page overview |
| Ctrl+G / Ctrl+Shift+G | Group the selected layers / ungroup the selected group |
| Ctrl+E | Merge the active layer into the one below |
| Ctrl+S | Save now |
| Esc | Cancel the current stroke, or go back to the gallery (saving first) |

Some page and layer operations have no shortcut and are reached with the pointer or pen only: deleting, duplicating, moving and renaming a page (the page overview's buttons, a drag and a double tap), and locking, renaming and deleting a layer (the layers panel's buttons and a double-click).

The map is `gitaverse_ui_model::keyboard::imagination` (rust-coding-standards.md §15.3).

## New drawing size

**New drawing** (and the **+** of an idea) opens the **New drawing** dialog over the gallery. Choose a size preset or type a custom one:

| Preset | Size |
|---|---|
| Full HD | 1920 × 1080 |
| Laptop (the default) | 2560 × 1600 |
| 4K | 3840 × 2160 |
| A4 portrait | 2480 × 3508 (300 dpi) |
| A4 landscape | 3508 × 2480 (300 dpi) |
| Square | 2048 × 2048 |

The **Width** and **Height** fields take whole pixels, from 16 to 8192 per side; the swap button turns portrait into landscape. A line shows the canvas memory the editor uses while drawing (five RGBA buffers: about 78 MiB for the default size, 158 MiB for 4K). **Create** is disabled while the size is not valid, and the error line says why. Enter creates, Esc cancels. The dialog starts at the size of the last drawing created (a setting that follows the user). The size belongs to the whole drawing: every page has it, and it does not change after the drawing is made.

## Pages

Each drawing is a notebook of pages, all of the drawing's size and paper, and the editor turns them like one.

- **Page bar**, under the canvas: the current page's name, the previous and next arrows (PgUp, PgDn; Home and End go to the first and last page), "Page n / N", **Add page** (or Ctrl+Enter: a blank page after the current one) and the **page overview** button. A tap on "Page n / N" opens a field: type a page number and press Enter, or tap anywhere else with the pen, to go there (Esc, or a number that is not a page, cancels). The buttons are 36 px, large enough for a pen.
- **Page turn**: going to the next or previous page slides the old page aside (to the left going forward, to the right going back) in 0.2 s; a jump farther away (the overview, a typed number, Home, End, a deleted page) fades it out instead. The new page is under it from the start: the pen draws on it at once and no stroke waits for the animation. **View** in the top bar has **Page-turn animation** to switch it off (and **Page spread**, below) (a setting that follows the user); it is also off when the system asks for reduced motion.
- **Page overview** (the bar's button or Ctrl+Shift+P; Esc or its close button closes it): every page as a card over the canvas, with a thumbnail, the page's name and "n / N". A tap on a card opens that page and closes the overview; a double tap or the pencil button renames it (Enter, or a tap anywhere else, keeps the name; Esc cancels; names are trimmed and cut to 80 characters). Each card has 32 px buttons, pen targets, to **duplicate** the page, **move it earlier** or **later**, and **delete** it (asked first: "Its layers go too (Ctrl+Z brings it back)"; the only page cannot be deleted); a card dragged onto another moves its page there. **Add page** is in the overview's header too.
- **Page spread**: the pages before and after the current one (up to two each side) show beside it, smaller, dimmed and blurred, tucked behind it. A tap turns to that page (a neighbour slides, two pages away fades). After the last page a **+** card adds a page. They only use the room beside the page, never cover it, and leave a 12 px gutter by its edge for strokes started off the paper; the wheel and a pinch over them still zoom and pan the canvas. They are hidden while zoomed in so far that there is no room, while the view is rotated and under the page overview. **Fit** leaves room for them. **View → Page spread** turns them off (a setting that follows the user).

Every action is a button, so pages work with only a pen.

Each page has its own layers and remembers its active layer. There is one undo history for the whole drawing: undoing a stroke drawn on another page, or a page that was added, deleted, moved or renamed, shows the page it touched. Thumbnails, the gallery card and the history show the first page.

## Layers and groups

The layers panel lists the current page's layers top first. Layers can be gathered into **groups** (folders), nested up to four deep; each row is indented by its depth.

- **Rows.** A layer row has its visibility, a thumbnail, its name, a **lock**, its opacity and up/down buttons. A group row has a disclosure button (collapse or expand; this is not saved in the file), its visibility, a thumbnail, its name, its opacity and up/down buttons.
- **Thumbnails.** A layer's thumbnail shows its strokes alone; a group's shows its layers composited with their own and their inner groups' visibility and opacity. The item's own visibility and opacity are shown by the row, not baked into its picture: a hidden layer or group (or one in a hidden group) has a dimmed thumbnail. Thumbnails keep the page's shape inside a 32 × 24 box, on the page's paper colour. They are drawn in the background half a second after an edit (at once when a page is first shown), and only those whose content changed are drawn again: a stroke redraws its layer's thumbnail and its groups', while hiding, renaming, locking or moving a layer redraws nothing. They are decorative, so screen readers skip them (the row's name says what it is).
- **Selection.** A click selects a layer (it becomes the layer strokes go to) or a group; Ctrl (Cmd) click adds or removes, Shift click selects the siblings in between. Selecting a group leaves the active layer as it is.
- **Toolbar.** **Add** (in the active layer's group), **Duplicate**, **Group** (Ctrl+G: the selected layers and groups, which must be in the same group), **Ungroup** (Ctrl+Shift+G: the group's contents stay in place, one level up), **Merge** (Ctrl+E: into the layer below in the same group), **Flatten** (a group into one layer), **Move out** (of the group) and **Delete** (a group is deleted with its layers, after asking). A button that cannot act is greyed and its tooltip says why. Deleting a group's last layer deletes the emptied group.
- **Up and down.** A layer's up button moves it past the layer above; at the top of its group it steps out of the group, and below a group it steps into it. Groups move past their siblings the same way.
- **Group visibility and opacity.** They apply to the group's layers by multiplication: a layer shows when it and all its groups are visible, at its opacity times its groups' opacities. A group is not drawn on a buffer of its own, so where two layers of a translucent group overlap they show through each other (unlike Photoshop or Krita, which would blend the group first). The opacity slider acts on the selected group when one group is selected ("Group opacity"), else on the active layer.
- **Lock.** A locked layer takes no strokes or fills and cannot be merged or flattened; it can still be renamed, moved, hidden and deleted.
- **Merge and flatten** bake the layers' (or inner groups') opacity into the strokes. A merged layer takes the higher of the two layers' opacities and each layer's strokes are scaled to match, so an opaque layer merged onto a translucent one stays opaque. That is exact where strokes do not overlap each other (within a layer or across the two layers) or every opacity is 1; where translucent strokes overlap the result differs a little. A layer with eraser strokes cannot be merged down, since its eraser would cut the layer below. Flattening a group with hidden layers asks first: "N hidden layers will be discarded".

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
| **Puck** (bottom-right corner until moved) | Centre: pan · top or bottom of the ring: zoom · left or right: twist to rotate · Fit, 100% · Undo, Redo (under them, so a pen alone can take back a slip) |
| The puck's grip (above the right of its ring) + drag | Move the puck anywhere over the canvas · double-tap the grip: back to the corner |
| Lower barrel button + drag (hovering or touching) | Pan |
| Upper barrel button + drag | Zoom around where you pressed |
| Back / forward buttons | Undo / redo |
| Trackpad pinch · two fingers · Ctrl/⌘ + scroll · wheel | Zoom · pan · zoom · zoom (Shift: rotate) |
| Tap with a brush | A round dot |

**While the pen tip is down.** Undo, Redo and the Back and Forward buttons wait until you lift the pen. A key that turns the page, adds a layer or a page, groups, merges, or opens the page overview or History first finishes the stroke. A button pressed by mistake never takes away the line under the pen. Escape still cancels the stroke you are drawing.

The puck can be hidden from **View** in the top bar, which also puts a moved puck back in the
corner. A moved puck keeps its place as a share of the canvas, so it stays inside the canvas
when the window or the panels change its size. The page bar is under the canvas, so the puck never covers it. The zoom percentage in the top bar opens
Fit, 50 %, 100 % and 200 %. What the barrel buttons send depends on the tablet driver: by
default on Linux the lower one is the middle button and the upper one the right button; on
macOS the Wacom control panel decides.

**Pen** in the top bar sets the pen pressure for every brush: from soft (a light touch already
draws wide and dark) to firm, and a minimum width, with a preview. It also tells you whether the pen's pressure arrives (see "Pen pressure" below). The popover never runs past the canvas: in a small window its upper part scrolls, and **Fit to my hand** and **Reset** stay in sight at its foot. It scrolls with the wheel or two fingers; a pen drags the scrollbar's thumb at the popover's right edge, which shows when the pen hovers there unless the system shows scroll bars only while scrolling (then enlarge the window to see the lower readings with a pen alone).

**Fit to my hand**, at the foot of the same popover beside **Reset**, sets that curve for you. Everyone presses differently: a hand that always presses hard gets lines of nearly one width, and a light hand never reaches the full width. Write or draw a few words with the pen, open **Pen** and press **Fit to my hand**:

- It measures how hard you pressed in the strokes of this session: the middle of each stroke (the first and last 15 % are left out, where the pen lands and lifts), in strokes long enough to count. Strokes drawn with a mouse or a trackpad are not measured, since their pressure is made up from the pointer's speed.
- Only strokes that show how you press to draw are measured: drawn with the pen's tip and the pencil, the ink pen, the marker or the airbrush. Erasing is left out, with the eraser tool or with the pen's eraser end (people press differently to rub something out, and the eraser end is another sensor than the tip; on Linux Gitaverse does not tell the pen's two ends apart yet, so there it is the eraser tool that is left out). So is a stroke you cancel with Esc before lifting the pen. A stroke you undo afterwards still counts: it was how you pressed.
- It then moves **Soft … firm** so that your usual pressure draws at half, between the thinnest and the widest line. If your firmest strokes stay below what the pen can sense, it also lowers the pressure that counts as full, a little above your firmest, and a line under the sliders says where it is ("Full pressure at 63% of the pen's range"). **Minimum width** stays as you set it.
- The button is greyed until enough was drawn, two to three seconds with the pen down. The line above it says how far it is ("Draw a few words more: 120 of 300 pen samples so far."), then "Ready", and "Fitted" once the curve is the one that fits you.
- The sliders stay yours to move afterwards, and **Reset** goes back to the linear curve over the pen's whole range. The curve is kept with your settings. The measurement is not: it is kept in memory, never written anywhere, and starts again when the Imagination tab is closed or Gitaverse restarts.

A fit is made from strokes drawn with the curve you had before. With the new curve you may press a little differently, so draw for a while and fit again if the lines still do not feel right.

Each brush has, in the side
panel, its size and opacity, **Smoothing** (0 draws exactly what the pen did. The default of 20
takes out the pen's jitter and then steadies the line just behind the pen: a slowly drawn line loses the hand's tremor and its width stops shivering, while handwriting keeps its size, its corners and its sharp tips, such as the top of a small u. The last bit of the line behind the pen, about 30 screen pixels, is still settling while you draw, and lifting the pen changes nothing you see but a skid at the end (below). When the pen lands or lifts, its tip often skids a pixel or two backwards, which a tapered end shows as a small knob or spur: the skid is cut off, so the line starts and ends cleanly. Only a tip that first runs backwards, within about 6 screen pixels and a twentieth of a second, while the pressure is still coming up (or already going), is cut, whatever the brush's size; a short stroke, a dot and a line that turns back in its middle stay as you drew them. A tip you meant that is just as short and quick is cut too: a quick tick loses most of a short leg of a few pixels, while a tick drawn more slowly, or with a leg of 12 screen pixels or more, keeps it. A mouse gives no pressure, so with it only the length and the time decide. A skid where the pen lands goes within the first moment of the stroke; one where it lifts shows while the pen is down, since you might go on, and goes when you lift it, even after you rested the pen at the end of the line. Higher values make long lines calmer still: above 20 the line also trails the pen on a short string, up to 16 screen pixels at 100, which rounds corners and makes small letters smaller, and is then steadied the same way), **Classic smoothing** under it (off by default; with it on, that brush steadies as it did before this steadying behind the pen existed: the same jitter filter and string, nothing evened out behind the pen, so the line's width follows every change of pressure, and no skid cut at the tips), what
**pressure drives** (size, opacity or both), **Tilt shading** (off by default: with it on, a
pen laid nearly flat draws up to 1.3 times broader and a little lighter, like a pencil's side;
a normal writing grip draws exactly as without it) and **Tapered ends** (the ink pen's default,
and available on every brush: each end narrows to a sharp point, never more than 30 % of the
stroke, so the stem of a small i keeps its body). While **Tapered ends** is on, the slider **Taper
length** under it sets how far from each end the line narrows: from 1 to 8 brush sizes in steps
of half a size, two and a half by default. A long stroke gets a more elegant entry with a longer
taper, but a small letter has little room for one and looks spindly, so a brush such as the ink
pen can keep a short taper while another keeps a long one (each brush keeps its own). A stroke
remembers the length it was drawn with: moving the slider changes the strokes you draw next, never
the ones already in the drawing. On a brush made very wide (a 120 px marker, a large airbrush) a long taper can make the line trail a fast pen while the stroke is drawn, because the whole stroke is drawn again with every pen sample until it is several tapers long; the pens at their usual sizes are not affected. The pencil and the airbrush
darken where a stroke crosses or goes back over itself; the other brushes do not, and separate strokes still build up. These settings, the pressure curve and the puck (whether it shows and where) are kept
in the app settings (`ui.imagination`) and come back in every drawing; switching brushes brings
back each brush's own. Over the canvas a circle shows the brush's size at the current zoom.

**How strokes are drawn.** A stroke is drawn as a smooth outline, the way a vector drawing program draws one, not as a row of round stamps. Imagination draws a smooth curve through the points the pen gave and works out, for every pixel, exactly how much of it the stroke covers. The width and tone follow the pressure smoothly along that curve, so a stroke whose pressure changes has clean edges with no steps or bumps, and a tapered end comes to a real point. The curve keeps sharp corners sharp even when the pen moves fast: it does not bulge before a corner or wobble after it. Lines are smooth at every zoom, in the thumbnails and in a 2× export. A stroke of the ink pen, the marker or the eraser never gets darker where it crosses itself; the pencil does, like graphite, and the airbrush builds up. While you draw, the stroke reaches the pen tip and already shows the end and the tap's dot it will have, so lifting the pen changes nothing, except that a skid back at the very end is cut then (see **Smoothing** above).

**How the brushes write.** Every brush follows the pen's pressure by default.

- The **ink pen** (6 px) stays fully dark, and pressure sets its width. Its ends taper to a sharp point, like a brush pen.
- The **pencil** (3 px, opacity 100 %) works like graphite on paper. A light touch (10 %) draws a faint line about half as wide; at a writing grip (35 %) it is about 60 % as wide and almost half dark; pressed fully it is full width and a little over half dark. Going over a line again darkens it, whether you lift the pen in between or not: going back and forth over a line in one stroke, crossing your own line in an X or a figure-eight, or scribbling over a patch darkens it with every pass, exactly as much as drawing those passes as separate strokes would. Two passes still stay below 85 %: use the ink pen for solid black. A pass is the pen going over a spot once: where the pen turns round (the bottom of an n's stem, drawn down and back up; the top of a u's right stem, drawn up and back down) the line keeps one pass of tone over its round end and about one line width behind it, so a turn shows no dark dot, and the second pass fades in over the next half width. Corners of about 70° or wider, curves and a closed loop's join do not darken (a loop up to about 16,000 px around, such as a frame drawn round a whole A4 page in one stroke); a corner sharper than that darkens a little on its inside, where the pen really did go over the same paper twice. The paper's ridges take the graphite and its pits stay nearly bare, so a light line's edge is broken by the paper's tooth, and a firmer press fills more of the paper and gives a cleaner edge. The line thins to a point where the pen lifts. The pencil's opacity still caps a whole stroke: at 50 % one stroke goes over itself towards 50 %, while separate strokes at 50 % build up towards black.
- The **marker** (24 px, opacity 80 %) keeps an even tone, and pressure sets its width: about 11 px at a light touch, 15 px at a writing grip and 24 px pressed fully.
- The **airbrush** (80 px, opacity 60 %) sprays a continuous mist with no stripes or rings, even where passes lie side by side. It narrows to 60 % of its size at a light touch, one pass at full pressure is about 55 % opaque at its centre, and going over an area again builds it up.
- The **eraser**'s pressure sets its width.

A tap, an i dot or a period is as dark as the line around it. If a light touch looks too faint for your handwriting, choose a softer curve in **Pen**, or let **Fit to my hand** choose it: the brushes bake in no softening.

The pencil's grain is a paper texture fixed to the page: the live stroke and the saved one match, two strokes over each other share it, and it looks the same in a 2× export and in the thumbnails (zoomed out and in the gallery's thumbnail it is averaged into the pencil's tone). Zoomed in it shows finer tooth instead of larger blobs. Only the pencil has it.

**Sharp when zoomed in.** Above 50 % on a Retina screen (and above 100 % elsewhere), the canvas is drawn from the strokes at the screen's resolution, so lines stay crisp at any zoom instead of showing square pixels. When you stop zooming, the view is drawn again at exactly that zoom after a moment, so a line is as sharp at 180 % as at 200 %. With this sharp drawing turned off, the canvas is drawn smoothly, and it shows single pixels only from 8 screen pixels per canvas pixel (800 %, or 400 % on a Retina screen).

**Even when zoomed out.** Below 100 % (50 % on a Retina screen) each screen pixel shows the average of the part of the canvas it covers, so a thin pencil or ink line stays a continuous line of even tone at any zoom, a whole A4 page fitted on a small screen included: it does not break into dashes or disappear where it falls between screen pixels. Lines thinner than a screen pixel look lighter, as they would on a photo of the page taken from further away. If zoomed-in drawing ever looks wrong, start Gitaverse from a terminal with `GITAVERSE_IMAGINATION_DETAIL=0` to compare, and report it.

**Drawings made before.** Strokes drawn with an older Gitaverse keep their points, their settings and their response: the same width and tone as before. They are drawn with the new smooth outlines, the new paper grain and the sharp zoom, so they look as good or better. Their ends stay as they were drawn (an older ink stroke's taper is part of its stored pressures, so it ends in a small round tip rather than a point). Only strokes drawn now use the new pencil, airbrush and pointed tapers, and `drawing.json` marks them (see `engine` below). In particular, a pencil stroke drawn before the pencil learnt to build up does not darken where it goes over itself; it looks exactly as it did. Opening a drawing does not change its file.

**Brush presets from before these changes.** Saved brush settings are migrated once; the setting `ui.imagination` now records `"brush_rev": 3`. Only values that still hold an old default change. The pencil's opacity 90 % becomes 100 % and its tilt shading on becomes off. The marker's opacity goes from 50 % to 80 % while its **Pressure drives** is still Size, and the airbrush's **Pressure drives** goes from Opacity to Both. A value you chose, the other brushes and the pressure curve are kept. A marker you really wanted at 50 %, or an airbrush at Opacity, has to be set again once.

## The `.imagination/` folder

```text
.imagination/
  <drawing>/drawing.json        vector data: every page of the drawing
  <drawing>/preview.png         thumbnail, 512 px on the long side, RGB
  <idea>/idea.json              marks an idea folder and keeps it in git when empty
  <idea>/<drawing>/...          drawings grouped in an idea (one level)
```

- **`preview.png`** is what the gallery shows: the drawing's first page, whichever page you were on when it was saved, shrunk the way the canvas is shown zoomed out, so every line keeps its ink and thin lines stay continuous. The same drawing gives the same file, so it changes in git only when the first page changes. If you quit with another page open right after changing the first page, the thumbnail is brought up to date the next time the drawing is saved: quitting writes your drawing and leaves out the thumbnail's redraw, which could take longer than the app may wait.

- **Names.** A folder's name is the drawing's or idea's name, so renaming a drawing is a folder rename that git records as a pure rename. Names are checked so they work on Linux, macOS and Windows. Folders whose name starts with a dot are ignored.
- **`drawing.json`.** `format` (`"gitaverse-imagination-drawing"`), `version` (2), `width`, `height`, `background` (`#rrggbb`), `pages` (one line per page: `id` such as `"p1"` and `name`, in the user's order), `groups` (one line per group, left out when there is none: `page`, `id` such as `"g1"`, `name`, an optional `parent`, `visible`, `opacity`) and `layers`. The layout is flat: each layer names its `page` and, when grouped, its `group`, so moving a layer into a group changes one line, and reordering pages changes only the `pages` lines (layers and groups are written page by page in page id order, bottom first). A layer has `page`, `name`, an optional `group`, `visible`, `opacity`, `locked` (written only when true) and `strokes`; a stroke has `brush` (`pencil`, `ink`, `marker`, `airbrush` or `eraser`), `color`, `size`, `opacity`, an optional `dynamics`, an optional `engine`, an optional `taper_length` and `points`, each point `[x, y, pressure]` or `[x, y, pressure, tilt_x, tilt_y]`.
- **Dynamics.** `"dynamics": "both+tilt"` records what pressure drove (`size`, `opacity` or `both`) and whether tilt shaded the stroke. It is written only when it differs from the brush's classic response (pencil: both; airbrush: opacity; the others: size; no tilt), so older files read and look exactly as before. The dynamics key did not change the format `version` (it was 1 then; the notebook pages and layer groups later moved it to 2): a Gitaverse of the same version that predates the key ignores it and draws the stroke with the classic response (and drops the key if it saves); the points are kept.
- **Engine.** `"engine": 4` (or `3`, or `2`), after `dynamics` (or after `opacity` when there is no `dynamics`), marks the response a stroke was drawn with. Engine 2 made every brush follow pressure clearly; engine 3 added the pencil on paper, the continuous airbrush and tapers drawn to a point (ink, marker and eraser keep engine 2's widths and tones); engine 4, which new pencil strokes get, makes the pencil build up where a stroke goes back over itself (its widths and tones are engine 3's). The other brushes' new strokes still get engine 3, so a drawing with no new pencil strokes is written as before and still opens in a Gitaverse that knows engine 3. A stroke without the key keeps the classic response it was drawn with. Every stroke, whatever its engine, is drawn with the current smooth outlines, so older files look as before or better. The key did not change the format `version`. A Gitaverse that predates the key ignores it and draws such a stroke with the classic response (and drops the key if it saves); the points are kept. A file with an engine number this Gitaverse does not know is not opened, so it is never saved over: a Gitaverse that knows only engine 2 does not open a drawing that has engine 3 strokes, and one that knows only engine 3 does not open a drawing that has engine 4 pencil strokes.
- **Tapers.** A stroke drawn with **Tapered ends** has `+taper` at the end of its `dynamics`, for example `"dynamics": "size+taper"` or `"both+tilt+taper"`. The taper is drawn from the stroke's length when it is shown, so it is not in the stored pressures. Older strokes have their taper in their stored pressures instead and are drawn as they are.
- **Taper length.** A tapered stroke whose ends are not two and a half brush sizes long (the length every taper had before it was a setting) has `"taper_length"` after `engine`, in brush sizes from 1 to 8 in steps of 0.5: `"dynamics": "size+taper", "engine": 3, "taper_length": 4.5`. A stroke at two and a half is written exactly as before and a stroke without the key reads as two and a half, so existing drawings do not change when saved. The key did not change the format `version`. A Gitaverse that predates it ignores it, draws the stroke with the two-and-a-half-size taper it always drew, and drops the key if it saves (the points and the taper are kept); a length that is not a multiple of 0.5 from 1 to 8 is not opened, so it is never saved over.
- **Deterministic.** Keys in a fixed order, two-space indentation, one stroke per line, coordinates rounded to 2 decimals and pressure, tilt and opacity to 3. Saving twice, or loading and saving again, gives the same bytes.
- **Versions.** A file with a newer `version` is not opened, and a save never replaces a newer file. A version 1 file (one page, no groups) opens as a one-page drawing; the first save writes version 2, and its git diff is the `version` line, the added `pages` block and one `"page": "p1",` line per layer: stroke lines do not change. A Gitaverse that only knows version 1 refuses a version 2 file and never saves over it. Old commits still open in the history, compare and restore.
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

**Export PNG** in the editor's top bar opens its options: **1×** or **2×** the canvas size and **Transparent background** (leave the paper out). A drawing with several pages adds **Current page** / **All pages**: all pages are written one file each, `<name>-01.png`, `<name>-02.png`, ... next to the chosen path (three digits from 100 pages), one page at a time in the background. **Export…** asks where to save with the platform's save dialog, starting in the repository folder, and writes the visible layers flattened. At 2× the strokes are drawn again at twice the size, so they stay sharp. The demo's exports go to disk too, although its sketchbook is in memory.

## History

The drawings are committed with the code, so git has their history. **History** in the editor's top bar (or H) opens the History panel in place of the brush and layer panel:

- **The versions.** Each commit that changed the drawing's `drawing.json`, newest first, with its summary, author, date (UTC) and a thumbnail drawn from that version. The list follows renames, so a drawing renamed or moved into an idea keeps its history. A **Working copy** entry comes first when the drawing has uncommitted changes (or unsaved edits).
- **Compare.** Choosing a version compares it with the one before it; the radio button beside another version compares against that one instead. The canvas shows the newer version dimmed, strokes only in the older one as red ghosts, and strokes only in the newer one at full strength over a green halo. Above the picture: a summary ("3 strokes added · 1 stroke removed · 1 layer change") and the layer changes (added, removed, renamed, opacity or visibility changed). Strokes are matched by their line in `drawing.json`: the format is deterministic, so a stroke that did not change has the same line. **Show drawing** (or Esc) goes back to the canvas.
- **Pages.** When more than one page changed (or pages were added, removed or renamed), chips under the summary name the changed pages ("Page 2 · Cover (added)"); a chip draws that page's compare. The compare starts on the current page when it changed. "pages reordered" is part of the summary when the page order changed.
- **Restore this page** replaces only the current page with its copy in the chosen version (matched by the page's id, when the canvas sizes are the same). One edit, undone with Ctrl+Z.
- **Restore this version** makes the chosen version the current drawing, every page. It is one edit: Ctrl+Z undoes it, and it is saved like any other edit, as an uncommitted change to commit or discard as usual.

In the gallery, each card says how many commits changed the drawing ("Changed in 4 commits", or "Not committed yet"), and a drawing with uncommitted changes has an **Uncommitted** badge.

**In a folder without git** there is no history yet: the History panel shows "Version history appears once this folder is a git repository." with an **Initialize git…** button (the "Initialize git repository" dialog), nothing can be compared or restored, and the gallery has no commit counts or badges. Once the folder is initialised, the open tab reads the history from git without being reopened.

The demo repository's sketchbook has a made-up history in memory: "Lanes and stars" was sketched loose, given stars, moved into the "Universe" idea and given brighter stars and a third lane; "Moon base" has two commits and uncommitted changes.

## Drawings in the diff pane

When a commit or the working copy changes a drawing (`.imagination/**/drawing.json`), the diff pane shows the two versions side by side as pictures (the commit's parent and the commit, or HEAD and the working copy) with **Open in Imagination**, which opens the repository's Imagination tab with that drawing in the editor. **Raw diff** in the pane's header switches to the JSON text and back. A drawing with several pages shows the pairs of its changed pages one under the other, each captioned with its page ("Page 2 · Cover"), at most six, with "Showing 6 of N changed pages" when there are more. A changed PNG image, such as a drawing's `preview.png`, shows as its two pictures too, instead of "Binary file". The working copy's side of a staged file is the file on disk (the index is not read).

## Saving

Edits are saved a moment (1.5 s) after the last change, when going back to the gallery, with Ctrl+S, when the tab closes and when the app quits. A save never interrupts a stroke: while the pen is down it waits, and it runs once you lift the pen. Going back to the gallery, closing the tab or quitting in the middle of a stroke keeps what you drew, and going back to the gallery while a save is still running saves your latest changes after it. Every write goes to a hidden temporary sibling that is then renamed over the file, so a reader never sees a half-written file.

When Gitaverse starts again, an Imagination tab that was open comes back showing the same drawing, at the same page, with the same zoom, rotation and pan (or the gallery, if that is what it showed); see [Reopening where you left off](desktop-ui.md#reopening-where-you-left-off). Closing the tab forgets that: opening it again starts in the gallery.

## How the files are reached

The view crate does no file I/O of its own. It reads and writes through `gitaverse_ui_model::imagination::ImaginationFs`, a view-model contract like `GitBridge`:

- `gitaverse-ui-repo`'s `PortImaginationFs` implements it over `gitaverse_ports::FileSystemPort`, the OS adapter of `gitaverse-adapter-os` (atomic writes, retries of transient errors, long paths on Windows);
- `gitaverse-desktop` builds that implementation once and injects it into each Imagination tab of a real repository;
- `MemoryImaginationFs` keeps the demo's sketchbook and the view tests' folders in memory.

Every operation is awaited in a task; nothing blocks the window's thread.

The history goes through `gitaverse_ui_model::imagination::ImaginationGit`, bound to one repository:

- `BridgeImaginationGit` answers it through the `GitBridge` (`path_history`, `read_at`, `uncommitted_paths`): `gitaverse-ui-repo`'s `RepoBridge` uses the core's `history.file` (`git log --follow`), `blob.read` and `status.get`, in the core's session of the repository's worktree (an Imagination tab has a path but no session, so the bridge asks `repos.open`, which answers the open session);
- `MemoryImaginationGit` keeps the demo's history and the view tests' in memory;
- a folder without git gets none: `AppState::imagination_git` says `NoGit` for its tab, `gitaverse-desktop` builds the view with `ImaginationView::without_git` (the History panel's "Initialize git…" opens the init dialog) and attaches a `BridgeImaginationGit` with `attach_git` once the folder is a repository.

The diff pane reads both sides of a pictured file through `GitBridge::file_versions` and draws a drawing with the `DrawingRenderer` that `gitaverse-desktop` injects (Imagination's own renderer; the diff crate does not depend on Imagination's).

## Drawing with an AI agent (MCP)

`gitaverse-imagination-mcp` is an MCP server that lets an AI agent such as Claude Code draw with Imagination's brushes. The agent sends pen strokes (points with pressure, or SVG paths sampled like a moving pen), looks at the result as a picture, and saves the drawing into a repository's `.imagination/` folder, where it shows up in the gallery like any other drawing. The strokes go through the same editor as a pen on the canvas (pressure curve, stabilizer, taper, brush settings) and the pictures through the same canvas viewport, so the drawing looks the same in the app. Its `set_pressure_curve` tool sets the pen pressure curve (firmness, minimum and top), so a curve can be tried without the app. It runs without a window.

```text
cargo build --release -p gitaverse-imagination-mcp
claude mcp add gitaverse-imagination -- /path/to/git-averse/target/release/gitaverse-imagination-mcp
```

The tools, the coordinate system, the client script `call.py` for use without an MCP host, and an example session are in [the crate README](../../crates/gitaverse-imagination-mcp/README.md).

## Pen pressure

On X11, pressure and tilt come from an XInput2 side channel on the app's own window (a second X connection that only reads tablet valuators).

On macOS, they come from the pen's own events: the app watches its window's tablet events with an `NSEvent` local monitor and passes every event on unchanged ([ADR-0008](../management/decisions/0008-macos-pen-unsafe-exception.md)). It also notices when the pen comes near the tablet and leaves it. While the pen's eraser end is near the tablet, the editor uses the eraser, and the tool you had comes back when you turn the pen round.

A pen's event on macOS carries its pressure twice: as the pressure of a mouse event, which the system keeps in 256 steps, and as the tablet's own reading, which has room for 65,536. The app uses the tablet's own reading as long as it is the same press as the other one, read finer: the two no more than one of the 256 steps apart. It keeps the mouse event's pressure when the tablet's reading is empty, and also when the two are farther apart: a driver that shapes them differently would otherwise change how your pen responds, so such a pen draws exactly as it did before, in 256 steps, and the status line counts those events. The pressure curve is applied to the reading used, and a stroke then stores its pressure in steps of 0.001. The difference shows most at the lightest touch with a soft curve, where one of 256 steps was a sixth of the whole range. Whether a tablet's driver fills the finer reading, and with the same press, can only be seen with the pen: "Last stroke" in the **Pen** popover says after every stroke how finely its pressure arrived (see below).

While the editor is open on macOS, the app also turns off AppKit's mouse coalescing, so the pen's moves arrive at the tablet's own rate (133 to 200 Hz) instead of once per display frame. The setting is restored when the editor closes.

Each pointer event is paired with the tablet sample of the same event: the oldest unused sample at exactly its position (the nearest one if none matches exactly). When the pointer has not moved since the last event (GPUI repeats the last drag while a pen rests), the newest sample is used, so pressing harder in place reaches the stroke. That sample's pressure, tilt and event time are used. The stroke is timed by the events' own clock rather than by when the app handled them. If a pointer event in the middle of a stroke finds no sample, it keeps the last pressure read (it is not extrapolated). A stroke only uses simulated pressure when it has no tablet sample at all. A press that matched a hovering sample, with pressure 0, counts as unknown: the first sample with pressure, if it arrives within four events or 40 ms, sets the pressure of the first points. Pressing harder without moving raises the first point of a stroke instead of being lost, and the pen lifting with pressure 0 does not shorten the stroke's last point. On macOS, plain mouse events that some drivers mix into a pen's stream no longer drop a stroke to simulated pressure; they are counted and shown in the status line.

Without a tablet (on macOS, with no pen near it), without XInput2, and on Wayland and Windows, pressure is simulated from the pointer's speed. Mouse and trackpad drawing work the same everywhere. The editor's top bar says which source is in use, for example `Pen pressure: macOS tablet, pen tip, pressure 0.42, tilt 0.10 -0.25`. Real pressure on Wayland and Windows needs a GPUI change. The crate README has the details and a manual test for macOS with a Wacom tablet.

### Checking that the pressure arrives

The **Pen** popover shows what the pen sends, so you can tell a pen that sends no pressure from a brush or a setting:

- **Status and live reading.** The status line names the source (for example `macOS tablet, pen tip` or `XInput2 <device>, range 0..65535`; in a Wayland session it says that pen pressure needs an X11 session). It ends with what the tablet has sent since Gitaverse started, such as `events seen: 1520 pen, 3 mouse, 2 proximity`; on a Mac, pen events meant for another window are counted too, and so are, right after the pen events (`1520 pen, 12 with pressures apart`), those whose two pressure readings did not agree, for which the mouse event's 256-step pressure was used. If plain mouse events arrived while the pen was near, the status adds a count ("3 plain mouse events during pen"). Under it, the live reading shows the raw pressure and what it is after your curve, such as `pressure 0.42 → 0.42 after curve`, or `no pen sample`.
- **Test strip.** Press on the strip with the pen: two bars show the raw and the curved pressure while you press, and a marker and a line ("Test press peak") keep the highest value of the press. It also follows a pen held still.
- **Last stroke.** After each stroke, the popover shows `Last stroke: 142 events in 0.71 s (200 a second): 138 pen, 4 filled, 0 simulated; pressure 0.08–0.86 before the curve, in fine steps`, with a small graph of the stroke's pressures (dots mark filled and simulated values). "Pen" events got a tablet sample, "filled" ones reused the last pressure read, and "simulated" ones came from the pointer's speed. The events a second count only the time the pen moved: a pause in the middle of a stroke does not lower them. A pen should send at least 120 events a second; with fewer, fast curves lose their shape. The line ends with how finely the pen's pressure arrived. `in fine steps` means the stroke's pen pressures took values between the 256 steps of an 8-bit reading, so the tablet's full pressure reaches the brush. `in 256 steps only` means every one of them sat on one of those 256 steps: on a Mac the tablet's driver sent nothing finer, or a tablet reading that was not the same press as the mouse event's (the status line then counts events "with pressures apart"); on Linux the tablet itself has 256 pressure levels. The line says neither when the stroke cannot tell: a tap, a stroke drawn with a mouse, or a pen held at one pressure or at full pressure.
- **Hints.** Once a pen has been seen, a line under the last stroke drawn with the pen says what to check (a stroke drawn with a mouse or a trackpad gets none). When every event of the stroke was simulated it says "No pen pressure reached the last stroke: the pen moved the pointer like a mouse. Check that the Wacom driver is installed and running." When the pressure range was under 0.15 wide, or some events were simulated, it says "Pressure barely changed. Check the Wacom driver and its Tip Feel". Under 100 events a second it says "Few pen events reached the last stroke (60 a second). Check the tablet's connection and driver." With any pointer, while the minimum width is 25 % or more, it says "Minimum width is 40%: every touch draws at least that wide and dark. Lower it or press Reset."
- **Trace.** Start Gitaverse with `GITAVERSE_PEN_TRACE=~/pen.csv`, draw a few strokes and the file gets one row for every tablet event and for every pointer event the stroke used (the time, its source, type, position, pressure, how it was matched and the pressure used). Pressures are written with six decimals, enough to tell each of the 65,536 levels apart. On a Mac, the row of each pen sample ends with two more columns, `tablet` and `nsevent`: the tablet's own reading and the mouse event's 256-step one, as the event carried them, so the file shows which of the two the driver fills; a row whose two readings were too far apart for the tablet's own to be used says `apart` in its `subtype` column. A trace can be replayed in a developer build with `cargo run -p gitaverse-ui-imagination --example pen_replay -- ~/pen.csv <outdir>`, which draws the strokes and prints the same counts and steps; traces recorded before the two columns existed still replay, and a file can be appended to. The trace holds only pen data and positions, never drawing content.

### Check your Wacom

1. **Driver.** Install the Wacom driver and check that the tablet is listed (on macOS, Wacom Center). Without the driver the system reports a pressure that is 0 or 1 only, and the pencil cannot show a gradient.
2. **Tip Feel.** The driver applies its own pressure curve before Gitaverse reads the pen. In Wacom Center's Pen settings, put Tip Feel at the middle (its default). A soft Tip Feel reaches full pressure early, and Gitaverse's curve then adds to it. In the Pen popover, press **Reset**: the linear curve over the pen's whole range, with a minimum width of 0 (moving the sliders there by hand leaves the full-pressure point of an earlier **Fit to my hand** where it was). On Linux, `xsetwacom get "<stylus>" PressureCurve` should print `0 0 100 100`, and `echo $XDG_SESSION_TYPE` should print `x11`.
3. **The readout.** Open **Pen** and press on the test strip with the pen. The status names the tablet. A light press should read about 0.05 to 0.15 and a firm press should reach about 0.9 to 1.0, with the pen held still. Write a word and read "Last stroke": it should show 0 simulated, at most a few filled, a pressure range wider than 0.3 and at least 120 events a second, and end with "in fine steps".
4. **The line.** Draw lines from light to firm with the pencil: the light ones are thin, faint and grainy, the firm ones wide and dark grey. With the ink pen the firm lines are wide and the light ones thin.
5. **If it is wrong.** A readout that stays at 0 or 1, or a narrow range, points at the driver or its Tip Feel. A line of "simulated" events means the pen did not reach Gitaverse: check that the status shows a tablet, then record a trace and send it with a note of the system and driver version. "In 256 steps only" on a Mac means the driver sends the pen's pressure in the mouse event alone, or sends a tablet reading that is not the same press (the status line then counts events "with pressures apart"): the lines still follow your pressure, in coarser steps; a trace of one stroke shows it in its last two columns.
