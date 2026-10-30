# gitaverse-ui-diff parity

Port of the diff view and the merge tool of the Electron prototype (`apps/desktop`, rust-port-plan.md §2, wave 6). Status: **ported** (2026-10-27): 3 of 3 TS cases, 43 Rust tests (20 GPUI view tests, 23 unit tests).

## Components

| TS component                               | Rust                                                                                                                                                                                                                                                                                                                                |
| ------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/components/diff/DiffView.tsx`         | `DiffView` (`src/diff_view.rs`): unified and split, word-level highlights, Stage/Unstage/Discard per hunk, line selection and Stage lines, whitespace toggle, History and Meld chips, empty state. The inline computations (hunks, header texts, the note, the rows, the hunk buttons) are pure functions in `rows` (`src/rows.rs`) |
| `src/components/diff/MergeTool.tsx`        | `MergeTool` (`src/merge_tool.rs`): current, base and incoming panes, one checkbox per conflict and side, take all, output with conflict markers, Mark resolved, close. Panes, labels and toggling are pure functions in `panes` (`src/panes.rs`)                                                                                    |
| `.chip-btn` as these two components use it | `chip::Chip` (crate-private): plain action chips, the mono whitespace toggle, labels hidden on narrow windows (`.nh`)                                                                                                                                                                                                               |

Large diffs are virtualised with GPUI Kit's `v_virtual_list`: only the visible hunk headers and lines are built. The unified layout scrolls sideways (TS `.code { overflow: auto }`) and hunk headers stay in view while it does (TS `position: sticky; left: 0`).

## Test files

TS cases count every `it`/`test` and every `it.each` row (rust-port-plan.md §6). The React components have no tests of their own: their behaviour is checked by the whole-window tests `App.test.tsx` (the demo) and `AppReal.test.tsx` (real repositories through the fake bridge). Each of those cases has one owner crate, the crate of the view it mainly exercises. The cases below are this crate's; the window-level ones are `gitaverse-desktop`'s.

| TS test                                                                                     | TS cases | Rust tests                                                         | Status |
| ------------------------------------------------------------------------------------------- | -------- | ------------------------------------------------------------------ | ------ |
| `apps/desktop/src/App.test.tsx`: line 158, `selects diff lines and stages them`             | 1        | `tests/views.rs`: `selects_diff_lines_and_stages_them`             | Ported |
| `apps/desktop/src/App.test.tsx`: line 168, `shows the split diff`                           | 1        | `tests/views.rs`: `shows_the_split_diff`                           | Ported |
| `apps/desktop/src/App.test.tsx`: line 249, `ticking individual conflicts writes the output` | 1        | `tests/views.rs`: `ticking_individual_conflicts_writes_the_output` | Ported |

In all: 3 TS cases (0 in the crate's own test files, 3 of `App.test.tsx`, 0 of `AppReal.test.tsx`), 3 ported, none waived.

How the ports read the TS steps:

- The TS test clicks `Palette.tsx` in the left panel (`gitaverse-ui-panels`) and the `1 conflict` pill of the graph (`gitaverse-ui-graph`). Those views are not this crate's, so the tests call the store actions those clicks run (`select_file`, `rebase_onto` and 1 s on the clock). Everything inside the diff view and the merge tool is clicked through the view.
- The test platform has no text system and no accessibility tree (see `gitaverse-ui-theme`'s canary). The ports therefore find elements by their debug selectors, the TS `.dl.selectable` lines and the `conflict 1 of 2` checkboxes. They check the store's state and which elements are drawn. The texts the TS tests read (`2 lines selected`, `1 of 2 conflicts unresolved`, the toast) are checked through the functions that produce them and through the store's toasts.

### Tests beyond the TS cases

The prototype tested these views only through the three cases above. These tests cover the rest of the views' behaviour:

| File                 | Tests                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| -------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tests/views.rs`     | empty state, demo hunk stage and unstage, discard asks for confirmation, Clear and unselecting a line, context lines not selectable, the whitespace, History and Meld chips with their toasts timing out, no hunk buttons or selection for a commit file, keyboard cursor (Up, Down, Home, End, Space, Enter, reset on another file), the code region as a tab stop, sideways scrolling with sticky hunk headers, a real repository (stage and unstage hunks, selected lines and the `Loading…` note, all through the fake bridge), show base, take all and Mark resolved (inert while unresolved), close, the output lines |
| `src/rows/tests.rs`  | unified and split rows, selection keys, word highlights, unpaired lines, accessible line names, demo and real hunks, the note (`Loading…`, error, core note, `No changes to show`), the compare label, hunk buttons per side, staged flags, texts, list measurement, cursor stepping                                                                                                                                                                                                                                                                                                                                        |
| `src/panes/tests.rs` | panes with and without base, titles and SHAs, lines per side, status and checkbox labels, element ids, toggling                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `src/diff_view.rs`   | row width, page size, row heights from the stylesheet                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |

## Deviations

- **Keyboard (an addition).** In TS, mouse users selected lines; the window's keys kept working everywhere. Here the code region is a tab stop. While it has focus, Up, Down, Page Up, Page Down, Home and End move a line cursor that screen readers follow (`aria_active_descendant`). Space or Enter selects the line under the cursor, or stages the hunk on a hunk header. These keys stop propagating, so while the diff has focus the window's Up and Down no longer step lanes. The cursor's ring shows only for keyboard focus, like `:focus-visible`. A click on a line also moves the cursor there.
- **Accessible names (an addition).** Each line is a list item named by its kind, numbers and text (`Added line 14: …`, `Unchanged line 5 (now 8): …`), and each side-by-side row by both sides. Hunk headers are groups named `Hunk @@ … @@`, and the floating bar is a toolbar named by its count. The merge output lines are list items, in a list named `Merge result` (TS `aria-label`).
- **The disabled Mark resolved button is inert.** TS kept the click on its `aria-disabled` button, which showed the info toast `Choose a side for every conflict first`. The theme's disabled `Button` is not clickable and not a tab stop (a `gitaverse-ui-theme` decision).
- **Empty lines of the merge panes keep their height.** In TS an empty `.merge-line` div collapsed to 0 px. Every pane and output line is 20 px here.
- **Word highlights are rounded divs; plain runs are styled text.** GPUI text highlights cannot be rounded, so highlighted words become their own element on `--addHl` or `--delHl` with the 3 px radius. Runs whose background is `transparent` share one styled text.
- **The note sits above the list, not inside it** (`Loading…`, errors, binary or untracked notes). It looks the same.
- **A reloading diff stays shown (Rust addition, 2026-10-29).** While the diff of the same file and side reloads after a live update, its hunks and note stay on screen and no `Loading…` note is shown; `Loading…` appears only while nothing of that file is shown yet.
- **Sizes TS set inline but the theme widgets fix:** the Unified and Split buttons (TS 24 px high, 12 px text; `SegButton` is 22 px and 11.5 px), the hunk buttons (TS 12 px text, Discard in `--muted`; `Button::small` is 11.5 px in `--text`), and the floating bar's buttons (TS 26 px; `Button` is 28 px).
- **Checkbox look.** The checkboxes are GPUI Kit checkboxes styled by the theme's Kit mapping. Their check mark is Kit's icon, which needs Kit's asset source; `gitaverse-desktop` installs it (see `gitaverse-ui-theme`).
- **The merge columns scroll both ways** (TS `overflow: auto`), with GPUI Kit scrollbars.

## Accessibility

Every interactive element has a stable id, a role and an accessible name, and is keyboard reachable in the TS order:

- The layout buttons, the chips (`aria-pressed` for the whitespace and Show base toggles), the hunk buttons, Clear and Stage lines, Take main, Take fix/crlf-diff, Mark resolved and Close (`Close merge tool`, tooltip `Close (Esc)`).
- The code region (`Changes in <path>`) and the checkboxes (`Take main · conflict 1 of 2`).
- The static text a reader needs (GPUI exposes no text without an id and a role; `gitaverse_ui_theme::widgets::static_text`): the diff header's path and comparison (`working copy vs HEAD`, `in <sha>`), the empty state's two lines, the merge tool's path, its status (`2 of 2 conflicts unresolved`, a status node announced when it changes) and the output pane's title and note. The status also carries a `merge-status:<text>` debug selector for the window tests.

Focus is visible: the theme's focus ring on buttons and chips, and the inset cursor ring on lines. The names cannot be asserted headless yet (rust-coding-standards.md §15.5). They are reviewed in code and in an AT-SPI dump of the built app (`gitaverse --dump-a11y`, ADR-0006 decision 5), which shows the lines named by kind and number and the header texts. The screen-reader checklist of ADR-0004 decision 9 runs on the built app before a release.

## Visual check

A throwaway binary rendered the diff (unified, split, narrow, light theme) and the merge tool under `xvfb-run`. The screenshots matched the prototype's layout, colours, fonts and icons. The binary was built outside the repository so that no `gpui-pre-platform` dev dependency was needed.
