# Accessibility

How the desktop app (`gitaverse`, GPUI) is exposed to screen readers, how to check it, and the screen-reader pass a person runs before a release. The release gate is [ADR-0004 decision 9](../management/decisions/0004-rust-and-gpui.md); the coding rules are [rust-coding-standards.md §15.5](rust-coding-standards.md#155-accessibility). Linux comes first: Windows and macOS keep their code but are not checked until the project returns to them. Last updated: 2026-10-28.

## How it works

GPUI builds an [AccessKit](https://github.com/AccessKit/accesskit) tree on every frame from the elements that have both an id and a role, and hands it to the platform adapter: AT-SPI on Linux (X11 and Wayland), UI Automation on Windows, the macOS accessibility API on macOS. GPUI builds the tree only after an assistive technology has asked for it (`Window::is_a11y_active`), so the app costs nothing extra without a screen reader.

Text that is not the name of an interactive element is invisible unless it goes through the theme's helpers (`gitaverse_ui_theme::widgets::{static_text, labelled, heading, announced}`, §15.5).

## What is exposed

| Area | Role and name | Notes |
|---|---|---|
| Window | `Window` named `Gitaverse`, holding an `Application` | |
| Repository tabs | `TabList` "Repositories", one `Tab` per repository (selected one marked), each with a "Close …" button | `Ctrl+T` opens a tab |
| Start screen | `Region` "Open a repository" with a level 1 heading, the lead text, the Open folder, Clone and Init new buttons (shortcut or hint as description), the search field and one button per recent repository | |
| Toolbar | `Toolbar` "Repository actions": Undo, Redo, Fetch, Pull, Push, Branch, Stash, Pop, Terminal, the palette button; shortcuts as keyboard shortcuts | A folder tab's is "Folder actions": Initialize git, Imagination, Terminal, the palette button |
| Folder home | `Main` "<folder>, folder" (a folder without git): the label "<path> · not a git repository" and three card buttons, "Open sketchbook", "Initialize git…" and "Reveal folder", each described by its card's title and text; "Reading the folder…" is a `Status`, a read error an `Alert` | The status bar holds the path, a `Status` "Not a git repository" and an "Initialize…" button |
| Branches and references | `Complementary` "Branches and references", a `Tree` "References" of branches, remotes, tags and stashes, filter field | |
| Commit graph | `List` "Commit graph" whose size is the number of loaded commits; one `ListItem` per commit on screen, named "Summary, author, relative date, refs, lane <lane>" (description "Commit abc1234"), with its position in the history; a merge with folded work adds "merged <branch>, N commits" before the lane, and its chip is a button | See [The commit graph](#the-commit-graph) |
| Branch lanes | `List` "Branch lanes" (the bar left of the graph, headed "Branches") whose size is the number of lanes shown; one `ListItem` per row named after its branch (a shared row: its summary, `a, b +2`), described by "HEAD · " on the checked-out lane, the second line ("↑1 ↓1", "remote only", "merged", "3 more remote branches") and, on a shared row, every name; each reports its place, and the selected lane is marked selected; Enter or Space goes to its newest commit (the window's Enter does not also commit: the row carries the `ActivatesOnEnter` key context), Shift+F10 opens its menu (on a shared row, "Go to" each of its branches) | The tooltip shows the same full names; no row is called "deleted branch" |
| Working changes | `List` "Working changes" with the headings "Unstaged N" and "Staged N", one button per file (path, description "Unstaged" or "Staged", selected one marked), Stage, Unstage and Discard buttons named after their file | |
| Diff | `Region` "Changes in <path>", one `Group` per hunk ("Hunk @@ … @@ …"), one `ListItem` per line on screen named by kind and number ("Added line 17: …", "Unchanged line 17 (now 19): …") | |
| Commit form | "Commit summary" and "Commit description" text fields, the Amend and Skip hooks check boxes, "Commit N files" (`Ctrl+Enter`) and "Commit and push" | |
| Details | `Complementary` "Details" with the selected commit's message, author and files as text | |
| Status bar | `ContentInfo` "Status" holding labels: "Branch develop, ↑1 ↓1", the operation in progress, the repository path (or the demo's fetch and LFS notes) | A running operation's progress is a `Status` |
| Dialogs | `Dialog` named by its title, focus moved in when it opens, trapped while open (Tab and Shift+Tab wrap inside it; menus and the palette do the same), Escape closes it and focus goes back; the body is text | Every dialog of the dump: shortcuts, branch, clone, push to a new remote branch, force push, pull request, reset, checkout, interactive rebase, the profile editor ("Profile and git identity": named fields, separate SSH private and public key fields each with a named "Browse…" button that opens the system file picker, the "SSH key in ~/.ssh" and "Signing key" pickers, a check box, the fields scrolling between a fixed title and fixed buttons, a save error as an alert under its field, which takes the focus and scrolls into view, every control scrolling into view as it takes the focus, check notes as polite status lines), "Initialize git repository" (the folder as a label, the "Default branch" field, the ".gitignore" and "Licence" pickers, three check boxes, an error as an alert under its field or above the buttons), confirmations, the command palette and Go to branch (`Dialog` "Go to branch", its query a `ComboBox` "Go to a branch, tag or merged work", its entries `ListBoxOption`s named after the branch, tag or merged work) |
| Toasts | `Status` (an error: `Alert`) named by the message, with the fix hint as description and the Undo, action and dismiss buttons; the message is a live region | The screen reader announces the message once when the toast appears; an error interrupts |

### The commit graph

The graph paints only the commits on screen and builds elements only for them, so a history of 100,000 commits costs the same per frame as one of 600 (§15.3). It is exposed the way virtualised lists are on the web and in native toolkits (WAI-ARIA `aria-setsize` and `aria-posinset`):

- The list reports its size: the number of loaded commits (AccessKit `size_of_set` on the "Commit graph" list). "Load older" adds to it.
- Each commit on screen is a list item with its position in the history, oldest first (AccessKit `position_in_set`, counted from 0; AT-SPI reports it as `posinset` counted from 1, with `setsize`). Commits on hidden lanes keep their place, so hiding a lane leaves gaps in the numbering.
- The selected commit is selected and is the list's active descendant, so a screen reader follows it while the graph has the focus.
- Commits of merged branches are folded into their merge commit and are not list items (the list's size counts the commits drawn). The merge's name says what it holds ("…, merged feature/x, 3 commits, lane main"; "…, merged into main, branch name unknown, 3 commits, …" when its message names nothing); its chip is a button in the tab order, named "Show 3 commits merged from feature/x" (or "Show 3 commits merged into main"), and Enter on the selected merge does the same: the details panel lists the folded commits as buttons, the one shown marked selected.
- The arrow keys move the selection (Left and Right along the lane through time, Up and Down between the lanes the graph shows; also H, L, K and J); Home and End (or Shift+H and Shift+L) go to the branch's first and newest commit, Ctrl+Home and Ctrl+End to the graph's oldest and newest, and Ctrl+G opens Go to branch. Every move scrolls the graph to the selected commit: it centres it in time, and moves vertically only when its lane is off screen. The commit a screen reader follows therefore always has its item, however far it is from where the walk started (`walking_a_hundred_thousand_commits_with_the_keyboard_keeps_the_selection_built` in `gitaverse-ui-graph`). Shift+F10 opens the commit menu. The canvas's description lists these keys.
- The vertical scrollbar's thumb can be dragged with the mouse; it is a `ScrollBar` named "Branches scrollbar" and takes no focus (J/K and Ctrl+G are the keyboard path).

There is no node for each of the commits off screen. ADR-0004 decision 9 was amended to say so, with the reasons.

### The changed-files trees

The commit's changed files and the working copy's unstaged and staged files are trees (`Role::Tree`) named "Changed files in 1a2b3c4", "Unstaged changes" and "Staged changes", each reporting its visible row count (`size_of_set`). The tree region is one tab stop and keeps the focus; the cursor row is its active descendant (GPUI's `aria_active_descendant`, set on the row itself). A row becomes the active descendant only in a frame where it is rendered: a move scrolls it into view first, so the reported node always exists, even in a 5,000-file tree whose other rows are not built.

Each row is a `TreeItem` with a name that carries what the screen shows: "store.rs, modified, 12 added, 3 deleted" (with "from <old path>", "untracked", "binary" or "not counted"), or for a group "src/store, folder, 4 files, 30 added, 2 deleted". Rows report their level (1 at the top), their position and set size among their visible siblings (counted from 0, as AccessKit counts), whether a group is expanded, and whether a file is the selected one. The keys are those of the tree pattern: Up, Down, Left, Right, Home, End, Enter and Space.

The composition bar's segments are buttons named after what they measure ("UI: 1,240 added lines, 46 percent") and announced as toggles (pressed while their files are the filter). Colour is never the only signal: segments are separated by a 1 px gap inside a 1 px outline, the legend names every colour with its share, and the chart colours (`chart1` to `chart6`, and `muted` for "Other") have at least 3:1 contrast against the surface in the dark, light and high-contrast themes (a `gitaverse-ui-theme` unit test computes it; WCAG 1.4.11). A focused segment draws the focus ring outside the bar, so even a 3 px segment shows focus.

### The repositories list of a folder home

The git repositories found below a folder (F-195) are a list (`Role::List`) named "Repositories in sketches" for the folder `sketches`. It is one tab stop and keeps the focus; the cursor row is its active descendant, and the cursor row alone shows the focus ring when focus came from the keyboard. The list reports its size (`size_of_set`: every row found, drawn or not, since a long list is virtualised) and each row on screen is a `ListItem` with its position among the rows shown (counted from 0, as AccessKit counts).

A row's name says what the row shows: "shop/api, branch main, 3 changed files, last commit fix login, 2 days ago", then "worktree of shop/api", "submodule checkout", "bare repository", "reached through a link", "open in a tab" and "selected" when they apply ("reading" while its summary loads, "could not be read: <reason>" when it failed). A row's check box is named after its repository, and its menu button "More actions for shop/api". The header line ("12 found", "Looking for repositories… 340 folders read") is a live region (`Status`; an error is an `Alert`). The header button is named "Open all 12 repositories" or "Open 3 selected repositories". The keys are Up, Down, Home, End, Page Up and Page Down (cursor), Enter (open), Space (select), Ctrl+A (select all), Escape (select none) and Shift+F10 (the row's menu). Colour is never the only signal: changes are a dot and words.

### Analyse with Claude

The bottom pane's tabs are a tab list named "Bottom pane". Its head holds one live region (`Role::Status`, polite) that announces each phase ("Waiting for Claude"), completion ("Analysis ready: 12 claims, 2 dropped") and cancellation; errors switch it to `Role::Alert` and interrupt (`announced` with `assertive`). A running card adds a `Status` named "Analysis running: …" and a progress indicator.

- **Impact map.** Canvas lines have no accessibility, so the same content is a list named "Impact list" (every file and candidate, drawn or not, each with its position and the list's size). The map itself is one tab stop (a group named "Impact map: N files, M links"): Up and Down move within a column, Left and Right across columns, Enter reveals; the active node is the active descendant. Nodes are buttons named "store.rs, Core, 3 changed symbols, affects 2" (", approximate" when some evidence is), candidates "Candidate (text match): RepoBridge, implements GitBridge"; the candidate popover is a dialog named after its place. Chains and their steps are buttons; a chain is a toggle.
- **Ledger.** One list named "Gained and lost" that reports its size; each item is named with its section, title and text ("Changed: rank ranks by score. Before: … After: …"). Marks are toggle chips ("Looks right", "Open issue"), never pre-pressed. The risk is a label "AI opinion: medium risk"; the deterministic signals are one label.
- **Tour.** A region named "Review tour"; the chapters are a navigation landmark of step buttons (the current one selected); skim chapters are disclosure buttons with `expanded`. Previous and Next are buttons; `[` and `]` (and `p` and `n`) work while the tour has focus and stop there. There is no Alt+Left or Alt+Right: those belong to the system and to screen readers' own navigation.
- **Dialogs.** "Send this change to Claude?" and "Claude analysis settings" are dialogs that take the focus, keep Tab inside and give it back when they close (to the Analyse button when it opened them from the keyboard). Every fact of the consent dialog is a label ("Cost: $0.07 to $0.33 (estimate)"); the files sent are a list of check boxes; files never sent are labels ending in "Never sent."; the prompt preview is a read-only document.
- **The masked API key field** is a password input named "API key" that exposes no value (GPUI Kit's masked input never writes its text into the tree); `check-a11y`'s `Expect::NoValue` fails if it ever does.

### Architecture

Architecture (F-197; [desktop-ui.md](desktop-ui.md#architecture)) is a second view of a repository or folder tab. Canvas lines have no accessibility, so everything a diagram draws is also in text a screen reader can reach, and the outline is the complete list.

- **The head.** A `TabList` named "Architecture diagrams" with its seven tabs (Overview, Context, Containers, Components, Data, Flows, CI/CD), then buttons for Refresh, Save (named with its state: "Save", "Saved") and Export. One live region at the right end of the head (`Role::Status`, `Role::Alert` for an error) announces each phase and result: "Architecture ready: 2 services, 2 data stores, 3 external systems", "Saved to .gitaverse/architecture.json", "Exported docs/architecture.md". The reading card's phase is a `Status` and a failed read an `Alert`. The toolbar's Architecture button is a toggle: it reports "pressed" while the view is shown, and its tooltip and name change with it.
- **The outline is the complete list.** A `Tree` named "Outline" that reports its size, with a section (level 1, expanded or collapsed, its count in its name) and its parts (level 2, with their position in the set and whether they are selected) in the order Services, Data stores, External systems, Actors, Components, Data, Environments, Pipelines, Flows, Config names and Notes. It lists every part of the model, drawn or not: a diagram draws at most 80 parts and 200 links, and the Overview and Details give the rest in words. It is one tab stop with the changed-files tree's keys (Up, Down, Left, Right, Home, End, Enter). A row of a part that the current tab does not draw says which tab does ("Drawn in Data"). Configuration names are listed by name only.
- **One tab stop per canvas.** Each canvas is one `Group` named with what it holds: "Containers diagram: 9 parts, 12 links". The keyboard's part is its active descendant (Up, Down, Left, Right, Home, End, Enter, Space, Escape, `+`, `-`, `0`, `1`; Tab leaves). Every part is a `Button`, selected or not, named with its name, its kind in words and its confidence word, in that order: "api, service", "stripe, external system", "worker, worker, approximate", "customer, actor, a guess"; a component is "core, component, layer Core"; a part that is not the repository's own and whose kind does not say so adds "external". The description of the button is its kind line and its path ("Worker · Node.js, BullMQ, services/worker"). Details gives the relations of a part as rows named in words ("api publishes to redis, queue emails"), so a link is read, not seen.
- **The legend's entries.** The legend is a disclosure button ("Legend") and its entries are buttons that report whether they are pressed, named with what they stand for: "Service or API, 1 part, highlight" (pressing or focusing one lights the parts of that kind), and, for lines, static text: "read from a file", "inferred (≈)", "a moving dot runs the way of the call" (with Motion off, "the arrowhead points the way of the call"). In Components the entries are the layers, in the order of the bands. The corner controls are a group named "Zoom and labels": Zoom out, Zoom in, Fit, and Labels as a toggle. **Motion** is a toggle, disabled and off while the system asks for reduced motion.
- **Details and evidence.** A `Region` named "Details": the part's header, attributes, evidence, relations and notes. An evidence row is a disclosure button (expanded or not) named with the file and lines, what matched and how sure the detector was ("docker-compose.yml:14-22, compose service worker, exact"); it opens the cited lines as text, with "names only" for the excerpt of an `.env` file, and **Open file** and **Copy path:line** are buttons. A relation row is a button named in words and selects the other part.
- **Tab order**, by group: the head, the canvas, the legend, the corner controls, the outline, Details. Focus moves into the view when it is shown and back to the window when it is left.
- **The Export dialog** is a `Dialog` named "Export architecture diagrams": focus moves in, Tab and Shift+Tab stay inside, Escape cancels and focus returns; the targets are radio buttons named by their path ("docs/architecture.md, linked from README.md", "README.md, as a section", "Another file…"), the seven sections are check boxes, and the files that will change, the preview and the note about the markers are text.
- **Known gap.** The lines of a diagram (the links) are not exposed: they are pixels. A screen reader gets every link through the relations of the part in Details and through the outline, not from the canvas, and nothing in the canvas says "there is a link between these two cards" when the keyboard moves from one to the next. A diagram's counts are in its group's name.

### Colour and motion

**Colour is never the only signal.** Each of the ten kinds of part has a colour, an icon and a word: the chip has the kind's icon, the card names the kind ("Worker · Node.js"), the legend and the outline say it in words, and a screen reader hears it in the part's name. A part that discovery is not sure of is shown by a dashed border, a chip ("≈ approx.", "guess") and the word "approximate" or "a guess" in its name, not by a colour. The exported diagrams do the same: each node wears its kind's class and says its kind in words, an inferred part has a dashed outline and a mark, and the legend lists what the document uses. In the high-contrast theme the cards are not tinted.

**How the colours were checked.** The theme's tests (`gitaverse-ui-theme`, `src/theme/tests.rs`) hold the numbers; they run in every theme:

- every kind colour has at least 3:1 contrast (WCAG 1.4.11) against `bg`, `panel`, `surface` and the card (`raised`), and `ink`, the icon on a kind's chip, at least 3:1 on every kind colour; the colours of NEW, CHANGED and REMOVED have at least 3:1 against the same surfaces, and a removed part's text keeps 4.5:1 also where a stripe of its hatch crosses a letter;
- the kinds stay apart for a reader who tells red and green apart worse: protanopia and deuteranopia are simulated at full severity (Machado, Oliveira and Fernandes 2009, in linear RGB) and the colours compared in OKLab, and the test fails when two neighbours in the legend are closer than 8.0, any two of the ten closer than 7.0, queue and pipeline closer than 8.0, or the nine kinds that can stand in one Containers diagram closer than 7.5. That is why the second signal above matters: some pairs are 7 to 9 apart, which is distinguishable but not generous.

The checks do not say what a person with another kind of colour vision sees, and contrast is measured on the theme's tokens, not on the pixels of a screenshot.

**Motion.** The app now follows the system's reduced-motion setting (macOS: System Settings, Accessibility, Display, "Reduce motion"; Linux: the settings portal's `reduced-motion`). `crates/gitaverse-desktop/src/motion.rs` reads it when the window is created and every time it becomes the active window, and gives a changed answer to GPUI's switch and to the view model (`AppStore::set_reduce_motion`); `GITAVERSE_REDUCE_MOTION=1` or `0` decides instead, for tests and demos, and then the system is not asked. With reduced motion:

- GPUI's own animations show their end state: the graph's halo and tooltip, the progress bar and Imagination's page turn;
- in Architecture nothing moves: the dots along the links are not drawn, a hover or a selection changes the highlight at once (no 140 ms fade), a new read replaces the picture at once (no 440 ms transition), Fit and the zoom keys jump (no 220 ms glide), and the **Motion** chip is off and disabled with the tooltip "Your system asks for reduced motion". The arrowhead of every link says the way of the call, and the legend says so ("the arrowhead points the way of the call"). Nothing is lost: the dots and the animations repeat what the arrowheads, the labels and the highlight already show.

With reduced motion off, **Motion** (on by default) turns Architecture's motion off for the app's run, and the dots rest by themselves ten seconds after the last touch of a diagram, so an idle view does not redraw.

## Checking it

### `cargo xtask check-a11y`

The automated check, on Linux. It needs no screen reader and no AT-SPI client.

```sh
cargo xtask check-a11y            # debug build
cargo xtask check-a11y --release  # the release build
cargo xtask check-a11y --dump target/a11y/tree.json   # check an existing dump only
```

1. It builds `gitaverse` and runs `gitaverse --dump-a11y target/a11y/tree.json` inside `dbus-run-session`, with its own `at-spi-bus-launcher` and `org.a11y.Status.IsEnabled` set on it (what a screen reader starting does, so AccessKit activates), under `xvfb-run`. `HOME`, the XDG directories and `XDG_RUNTIME_DIR` point into `target/a11y`, and `DISPLAY`, `WAYLAND_DISPLAY` and the session and accessibility bus addresses are removed, so nothing of the user's session, configuration or display is used. The run's output is in `target/a11y/run.log`.
2. The app walks 50 screens, driving the store as its own controls do: the start screen, the start screen while a folder opens, the demo repository, a merge with its folded commits listed (its chip's action), the same work on a row of the branch bar with "Show merged work" on (`merged-lanes`), the command palette, Go to branch (`palette-branches`), the shortcuts, branch, clone, push to a new remote branch, force push, pull request, reset, checkout and interactive rebase dialogs, the profile editor over a fictional profile and SSH key (`dialog-profile`), with a save error on its email (`dialog-profile-error`), with two halves of different SSH keys (`dialog-profile-ssh-error`) and signing with a GPG key (`dialog-profile-gpg`), a discard confirmation, the toast that confirming leaves, a commit's changed-files tree with one folder closed (`changed-files-commit`), the working copy's trees (`changed-files-wip`), the commit's tree again in the high-contrast theme (`changed-files-commit-hc`), and "Analyse with Claude" on the demo's working copy: the impact map with a candidate's popover open (`analysis-impact`), the ledger (`analysis-ledger`), the tour (`analysis-tour`), the consent dialog (`analysis-consent`), the settings dialog with the default Claude Code backend and a fixed CLI status, since the dump never runs the user's `claude` (`analysis-settings`) and with the API key backend (`analysis-settings-key`), and a run in progress (`analysis-running`), then the demo's Architecture: on its Overview (`architecture`), its Containers diagram with the API selected, so its details and evidence rows are in the tree, and the legend open (`architecture-containers`), and the Export dialog in its Ready state over a fictional plan (`dialog-arch-export`), a commit's changed drawing shown as pictures in the diff pane (`diff-drawing`), then Imagination: the demo's sketchbook tab (`imagination-gallery`), the new-drawing dialog with its canvas sizes (`imagination-new`), "Lanes and stars" in the editor (`imagination-editor`), its History panel (`imagination-history`), the compare of its newest commit (`imagination-compare`), a paint-bucket fill (`imagination-fill`), the export options (`imagination-export`), the zoom tool with its side-panel section and the navigation puck (`imagination-navigation`), the pen pressure settings (`imagination-pen`), a second page added with the page overview open, listing both, and the page bar under the canvas (`imagination-pages`) and the first page's two layers grouped (`imagination-groups`); the Imagination steps act on the window's view rather than the store; then a folder without git in its folder tab (`folder-home`) and its "Initialize git repository" dialog (`dialog-init`), and the release notes dialog over a fixed changelog (`dialog-whats-new`). After each step it writes GPUI's tree (`Window::debug_a11y_tree_json`), which is the tree the AT-SPI adapter serves.
3. The task checks the trees against its rules (`RULES` in `crates/gitaverse-xtask/src/a11y.rs`, one entry per requirement, each tested on small fixture dumps):
   - every screen: the root is the `Gitaverse` window, and every interactive node (an interactive role, or anything that takes a click) has a non-empty name;
   - start screen: the "Open a repository" heading and the "Repositories" tab list;
   - opening: a progress indicator named "Opening …" after the folder;
   - repository: the "Commit graph" list reports its size, each item has a name and its own position below the size, at most one is selected; the "Branch lanes" list does the same, with a row named "develop"; no node is named "deleted branch"; the "Unstaged …" heading; the "Status" region and its "Branch …" text;
   - merged-lanes: a lane row named "feature/word-diff", and no node named "deleted branch";
   - palette, Go to branch, every dialog and the confirmation: a `Dialog` with a name, holding the focus; Go to branch is the `Dialog` "Go to branch" with the `ComboBox` "Go to a branch, tag or merged work" and a `ListBoxOption` "main";
   - profile editor: the "Profile and git identity" dialog; text inputs named "Display name", "Name (user.name)", "Email (user.email)", "SSH private key" and "SSH public key (.pub)"; buttons named "Browse for the SSH private key" and "Browse for the SSH public key"; combo boxes named "SSH key in ~/.ssh" and "Signing key"; the check box "Use this identity for git (writes your global git config)"; Save and Cancel buttons; the title bar's profile button named "Alex Example, edit profile"; on the error screen, an `Alert` with the email's message; on the SSH error screen, an `Alert` starting "This public key does not belong"; and on the GPG screen, a text input named "GPG key id (user.signingkey)";
   - folder home: the "Open sketchbook", "Initialize git…" and "Reveal folder" buttons, the "… · not a git repository" label, the toolbar's "Initialize git" button, and the status bar's `Status` "Not a git repository" and "Initialize…" button; and the Repositories list (`Expect::VirtualList("Repositories in sketches")`: it reports its size, every row has a name and its own position below it, at most one is selected), a row named "shop/api, branch main, 3 changed files, last commit fix login, 2 days ago" and the header's "Open all …" button;
   - init dialog: the "Initialize git repository" dialog; the "Folder …" label; the "Default branch" text input; the ".gitignore" and "Licence" combo boxes; the check boxes "Add a README.md", "Add a licence" and "Make a first commit (as …)"; Initialize and Cancel buttons;
   - release notes: the "What's new in Gitaverse" dialog; the "New" heading and the "New" list; the "Fixed" heading; a list item starting "Open any folder, even without git. " and one starting "Updated: "; the "See all shortcuts: The shortcuts sheet is readable" button; the "Close what's new" and "Close" buttons;
   - toast: a `Status` or `Alert` named "Discarded changes to …";
   - changed-files screens (`Expect::VirtualTree`): the "Changed files in …", "Unstaged changes" and "Staged changes" trees report their size; every `TreeItem` below a tree has a name, a level of at least 1 and a position below its own set size; at most one is selected; the active descendant, when one is reported, is a node of the dump; and a composition bar segment is a button named "UI: …".

   - analysis screens: the "Impact list" and "Gained and lost" lists report their size; a "Candidate (text match): …" button and its popover; "Looks right" and "Copy as PR notes" buttons; the "AI opinion: …" label; the tour's "Step N of M" progress indicator with Next and Previous; one `Status` or `Alert` on every analysis screen; both dialogs hold the focus; the consent dialog's "Cost: …" label; a running analysis's "Analysis running …" status; the default settings' "Claude Code …" status label; and, on the API key screen, `Expect::NoValue("API key")`: a text input named "API key" exists and no node of that name exposes a value.
   - Architecture screens: the toolbar's "Architecture" button; the `TabList` "Architecture diagrams" with its seven tabs (Overview, Context, Containers, Components, Data, Flows, CI/CD); the outline, a `Tree` named "Outline" with a row named "api, service"; on the Containers diagram, the canvas `Group` "Containers diagram: …", a part named after itself and its kind in words ("api, service"), an inferred part whose name ends with ", approximate", the "Legend" button, the legend entry "Service or API, 1 part, highlight" and the "Motion" toggle; the Export dialog "Export architecture diagrams" holding the focus, its targets as named radio buttons ("docs/architecture.md, linked from README.md", "README.md, as a section", "Another file…"), its seven section check boxes, and Cancel and Export.
   - Imagination screens: a tab named "… · Imagination"; the gallery's "Imagination" heading and an "Open …" button per drawing; the editor's "Drawing canvas", its named sliders and the "Pen pressure: …" label that says where pressure comes from.

   A rule whose screens are missing from the dump fails, so a run that stopped early never passes.

Exit codes: 0 passed (known gaps are listed but do not fail), 1 a rule failed, 2 a tool is missing, the build or the run failed, or the dump is malformed. On Debian or Ubuntu the tools are `sudo apt install dbus-daemon at-spi2-core libglib2.0-bin xvfb xauth`. The run takes about 40 s after the build.

What it does not check: what a screen reader says, live-region announcements (the dump has no `live` property), keyboard behaviour (the view tests do that), contrast (the chart colours and the ten kind colours have unit tests instead: see [Colour and motion](#colour-and-motion)).

### `gitaverse --dump-a11y <file>`

The dump on its own: once an assistive technology has activated accessibility, the app walks the screens above, writes `{"format": "gitaverse-a11y-dump/1", "screens": [{"name": …, "tree": …}]}` and quits. Without an assistive technology it gives up after 30 s with exit code 1. Debug builds add each node's element id and source location, which helps to find the element behind a failure.

### Inspecting the live tree

- **Accerciser** (`sudo apt install accerciser`, not installed on the development machine) browses the AT-SPI tree of a running app, with roles, names, states and the `posinset` and `setsize` attributes.
- **Python and AT-SPI** (`python3-gi` with `gir1.2-atspi-2.0`): `crates/gitaverse-desktop/examples/gpui_spike/a11y/atspi_dump.py` prints the tree of every application on the accessibility bus; `a11y_orca.sh` next to it runs the app and Orca in an isolated session and keeps Orca's `SPEECH OUTPUT` log (Orca speaks into a speech system that does not exist).
- **What was seen on 2026-10-28** (an isolated session as above, the demo opened through AT-SPI's click action): the "Commit graph" list with 14 list items such as "Update Electron to 38, Lena Fischer, 1 month ago, origin, lane main" carrying `posinset` 25 and `setsize` 27; the "Working changes" list; the headings "Working changes on develop", "Unstaged 5" and "Staged 2"; the "Status" landmark. Pressing Stash through AT-SPI produced one `object:announcement` event, "Stashed 6 files", from the toast's message, and name-change events for the "Unstaged 0" and "Staged 0" headings. Nobody listened to Orca for these checks.

### View tests

GPUI's test platform never activates accessibility (gpui-pre 0.3.9), so `Window::debug_a11y_tree_json` is `None` in view tests and they cannot assert names. This is upstream: a change to activate accessibility in `TestPlatform` is proposed to GPUI (ADR-0006 decision 5), and GPUI is not forked for it. `gitaverse-ui-theme`'s canary test `the_test_platform_does_not_record_the_accessibility_tree_yet` fails when an upgrade changes that; from then on view tests assert their names too. Until then the view tests check behaviour (focus, keyboard, which elements exist) and `check-a11y` checks the tree of the built app.

## Known gaps

| Gap | Effect | Plan |
|---|---|---|
| GPUI Kit 0.8.0's `Input` puts its role and name on its frame element, but the keyboard focus on the inner text element, which has no node | While a text field has the focus (the palette query, the branch name, the commit summary and description, the search fields), GPUI reports no focused node and the screen reader stays where it was. `check-a11y` lists it as a known gap for the palette and the branch dialog | An upstream fix in GPUI Kit (the frame element should report the focus of its text element); a bump that brings it removes the known-gap exception from `check-a11y` |
| GPUI has no builder for AccessKit's `live` property | `announced` sets it through `a11y_synthetic_children`; the running operation's progress and the commit form's error are a `Status` and an `Alert` without it, so they are not announced on their own | Use `announced` there too; propose a builder upstream |
| The diff's line items have no size or position in set | A screen reader cannot say "line 12 of 300" in the diff | Same pattern as the graph |
| The test platform records no tree | View tests cannot assert names | Upstream change (above) |
| The lines of an Architecture diagram are pixels, not nodes | A screen reader cannot follow a link from one card to the next on the canvas | The outline lists every part and Details lists the relations of the selected part in words; a canvas that exposes its links needs a GPUI change |
| Windows and macOS are not checked | UI Automation and the macOS API get the same AccessKit tree, but nobody has looked | Deferred with the Windows and macOS work |

## The screen-reader pass

Run before every release, on the release build, by a person listening to the screen reader. The automated check passes first. Record the result in the release's pull request: the date, the build, the reader and its version, and for each step "as expected", or what was heard instead.

### Linux: Orca

Set up:

1. Use a normal desktop session (GNOME or another with AT-SPI) and turn Orca on (`orca`, or Super+Alt+S in GNOME). Orca 46.1 was installed on the development machine on 2026-10-28.
2. Build and start the app: `cargo build --release -p gitaverse-desktop && target/release/gitaverse`.
3. Orca's own keys: Insert (desktop layout) or Caps Lock (laptop layout) is the Orca key; KP_Enter (desktop) or Orca+Enter (laptop) is "where am I", which repeats the current item.

The "Expect to hear" column is what the exposed names and roles should produce; Orca's exact wording and order vary with its settings and version. None of it has been heard yet.

| # | Do | Expect to hear |
|---|---|---|
| **Start screen** | | |
| 1 | Start the app | "Gitaverse frame", then the focused element |
| 2 | Tab through the start screen | "Open folder push button", "Clone push button", "Init new push button", the search field, "gitaverse-demo push button", "New tab", "Profile, edit profile push button" (with a profile: its name, "…, edit profile") |
| 3 | Orca's heading navigation (H in browse mode, or flat review) | "Open a repository heading level 1" |
| **Opening a repository** | | |
| 4 | Tab to "gitaverse-demo" and press Enter (or `Ctrl+O` and pick a folder in the system dialog, which is GTK's and read by Orca as usual) | The tab "gitaverse-demo, selected"; the window's content changes to the repository |
| **Graph navigation** | | |
| 5 | Tab until the graph | "Commit graph list" and its description ("Time flows to the right. Arrow keys move between commits and lanes, Home and End go to the branch's first and newest commit, Ctrl+G goes to a branch, Shift+F10 opens the commit menu.") |
| 6 | Press Left | The selected commit: its summary, author, date, refs and lane, for example "Update Electron to 38, Lena Fischer, 1 month ago, origin, lane main"; with position speaking on, its place ("25 of 27") |
| 7 | Press Left ten more times, then Up and Down | Each move announces the newly selected commit; the graph scrolls with it |
| 8 | Press Shift+F10, then Escape | The commit menu and its items; Escape closes it |
| 8a | Press Ctrl+G, type "oauth", press Enter | "Go to branch dialog", the query "Go to a branch, tag or merged work", the highlighted entry ("feature/oauth-login"); Enter closes it and the newly selected commit is announced |
| **Staging** | | |
| 9 | Press Right until "Working changes" is selected, then Tab to the file list | "Unstaged 5 heading", then each file as "src/palette/rank.ts push button, Unstaged" |
| 10 | On a file, press S (or Tab to "Stage src/palette/rank.ts" and press Space) | The file moves to the staged list; the headings' counts change when they are read again (the change itself is not announced) |
| 11 | Press U on a staged file | It moves back; "Unstaged" in its description |
| **Committing** | | |
| 12 | Tab to the commit summary and type a summary | Known gap: Orca may not announce "Commit summary entry" (see Known gaps); typed text is echoed only if Orca tracks the field |
| 13 | Press Ctrl+Enter | The toast announced once, for example "Committed "Rank palette results"", without its buttons |
| **A dialog** | | |
| 14 | Press Ctrl+/ | "Keyboard shortcuts dialog", then its content |
| 15 | Press Escape | The dialog closes; focus is back where it was and Orca announces it |
| 16 | Press Ctrl+B | "Create branch at … dialog"; the "Branch name" field has the focus (known gap: possibly silent) |
| 17 | Press Tab, Shift+Tab | Focus stays in the dialog: "Cancel push button", "Create push button", the field |
| 18 | Press Escape | The dialog closes |
| **The profile editor** | | |
| 19 | Shift+Tab (or Tab) to the profile button in the title bar and press Enter | "Profile and git identity dialog"; the "Display name" field has the focus (known gap: possibly silent) |
| 20 | Tab through the dialog | "Name (user.name)", "Email (user.email)", "SSH key in ~/.ssh combo box", "SSH private key", "Browse for the SSH private key push button", "SSH public key (.pub)", "Browse for the SSH public key push button", "Signing key combo box" (and, for "A GPG key", "GPG key id (user.signingkey)"), "Use this identity for git (writes your global git config) check box checked" and its explanation, "Cancel push button", "Save push button"; each field, picker, button and the check box scrolls into view as it takes the focus |
| 20a | On "Browse for the SSH private key", press Enter; choose a key file in the picker | The system file picker opens (in `~/.ssh` on Linux), titled "Choose your SSH private key"; after choosing, focus is back on the Browse button, the private key field holds the file and the public key field the `.pub` next to it, with "Filled the public key from the file next to it." read politely |
| 21 | Clear the email, type "x", press Enter | The error under the email announced once; focus on the email field |
| 22 | Press Escape | The dialog closes, nothing is saved; focus is back on the profile button |
| **A toast** | | |
| 23 | Select a working file, press the Discard button, then "Discard changes" in the confirmation | The confirmation: "Discard changes to rank.ts? dialog" and its text; then "Discarded changes to rank.ts" announced once |
| **A folder without git** | | |
| 24 | Open a folder that is not a git repository (Ctrl+O) and Tab through the window | "Initialize git push button", "Imagination push button", "Terminal push button", the palette button, then "Open sketchbook push button", "Initialize git… push button", "Reveal folder push button" (each with its card's text as description), then "Initialize… push button" in the status bar |
| 25 | Press Enter on "Initialize git… " | "Initialize git repository dialog"; the "Default branch" field has the focus (known gap: possibly silent) |
| 26 | Tab through the dialog | ".gitignore combo box None", "Add a README.md check box checked", "Add a licence check box not checked", "Licence combo box MIT", "Make a first commit (as …) check box checked", "Cancel push button", "Initialize push button" |
| 27 | Type a space into the branch name and press Enter | The error under the field announced once; focus on the field |
| 28 | Press Escape | The dialog closes; the folder tab is unchanged |

### Windows and macOS

| Platform | Reader | Status |
|---|---|---|
| Linux | Orca | Checklist above; not run yet |
| Windows | NVDA | Deferred: Windows is not checked until the project returns to it |
| Windows | Narrator | Deferred |
| macOS | VoiceOver | Deferred |

The same steps apply when they are taken up; the names and roles come from the same AccessKit tree, through UI Automation and the macOS accessibility API. A platform whose pass fails ships as a preview (ADR-0004 decision 9).
