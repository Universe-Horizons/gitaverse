# Desktop app (`gitaverse`)

The Gitaverse desktop app: the `gitaverse` binary of the `gitaverse-desktop` crate, built on GPUI and GPUI Kit ([ADR-0004](../management/decisions/0004-rust-and-gpui.md), [ADR-0006](../management/decisions/0006-gpui-spike.md)). It implements the Claude Design prototype **"Gitaverse v2"** (imported 2026-10-23), which was built from the [UI prototype brief](ui-prototype-brief.md). It runs the headless core in the same process and calls it through the typed API client. The coding rules are in [rust-coding-standards.md §15](rust-coding-standards.md#15-ui-layer). It was ported in wave 6 of the [Rust port plan](../management/rust-port-plan.md#wave-6-gpui-app) from the Electron and React prototype, which was retired on 2026-10-27 ([History](#history-the-electron-prototype)).

> **Status:** the desktop app opens **real repositories** through the headless core: open a folder, use the recent list, drop a folder on the window, or pass a path on the command line. Everyday operations run in git: staging, commits, branches, stashes, fetch, pull, push, merge, rebase and undo. A few features are still demo-only (see [Real repositories](#real-repositories)). The prototype's in-memory demo repository (`gitaverse-demo`) is still one click away on the start screen.

## Run it

On Linux, GPUI needs the `libxkbcommon`, `libxkbcommon-x11` and `libwayland` development files (`sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libfontconfig-dev libfreetype-dev libxcb1-dev`). Without root, `cargo xtask syslibs` creates a local shim under `target/syslibs` that `.cargo/config.toml` already points at (rust-coding-standards.md §15.8). Windows and macOS need no extra packages.

```sh
cargo run -p gitaverse-desktop                         # start screen; the demo repository is one click away
cargo run -p gitaverse-desktop -- ~/code/my-repo       # open folders straight away (one tab each)
cargo run --release -p gitaverse-desktop -- .          # optimised build (much faster graph and diffs)
cargo build --release -p gitaverse-desktop --bin gitaverse   # → target/release/gitaverse

# checks
cargo test -p gitaverse-ui-model -p gitaverse-ui-repo -p gitaverse-ui-theme -p gitaverse-ui-graph \
  -p gitaverse-ui-panels -p gitaverse-ui-diff -p gitaverse-ui-overlays -p gitaverse-ui-imagination \
  -p gitaverse-desktop \
  --all-features                                       # headless: no display needed
xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test   # first frame on a virtual display, exit 0
```

Command-line options: `--smoke-test` opens the window, waits for the first frame and quits (exit code 0 when a frame was drawn); `--dump-a11y <file>` writes GPUI's accessibility tree to `file` once an assistive technology has turned accessibility on (the AT-SPI job of [ADR-0006](../management/decisions/0006-gpui-spike.md) decision 5); other options are ignored. Folders named on the command line open in addition to the tabs reopened from the last session, and the last one becomes the active tab ([Reopening where you left off](#reopening-where-you-left-off)); `GITAVERSE_NO_RESTORE=1` starts without them. Animations follow the system's reduced-motion setting (macOS: Accessibility, Display, "Reduce motion"; Linux: the settings portal's `reduced-motion`), read when the window opens and whenever it comes to the front; with reduced motion GPUI's own animations (the graph's halo and tooltip, the progress bar, Imagination's page turn) show their end state and nothing in Architecture moves. `GITAVERSE_REDUCE_MOTION=1` reduces motion and `GITAVERSE_REDUCE_MOTION=0` keeps it, whatever the system says (the system is then not asked): for tests, demos and screenshots. Recent and favourite repositories live in the core's app state, as in the Electron app.

Short form: `cargo desktop [<path>...]` is a cargo alias (`.cargo/config.toml`) for `cargo run -p gitaverse-desktop --bin gitaverse --`.

## Crates

| Crate | What it holds | Port of (retired `apps/desktop`) |
|---|---|---|
| `gitaverse-ui-model` | The view model: types, graph, diff, merge and rebase models, fuzzy finder, demo data, the store with every user action, the keyboard map, the `GitBridge` contract (no GPUI, no I/O) | `src/model`, `src/state`, `src/data/demo.ts`, `shared/bridge.ts` |
| `gitaverse-change-map` | How a changed path is classified: its layer (`ui.diffLayers` or the built-in rules), package, code/test/docs kind and the code a Rust test covers, with a linear-time glob matcher (no GPUI, no I/O; Rust addition) | none |
| `gitaverse-ui-repo` | The real-repository backend: `RepoService` over the in-process core and the "Universe" layout (no GPUI) | `electron/repo` (`service.ts`, `layout.ts`) and the bridge half of `electron/main.ts` |
| `gitaverse-ui-theme` | Dark, light and high-contrast themes from the design tokens, the embedded Geist fonts, the icons, shared widgets, text helpers for screen readers, and `StoreHandle` | `styles/tokens.css`, `styles/app.css`, `components/Icon.tsx`, `state/context.tsx` |
| `gitaverse-ui-graph` | The Universe canvas: lanes, stars, edges, tooltips, search, zoom, lane drag and drop; virtualised, one accessible row per visible commit | `components/graph` |
| `gitaverse-ui-panels` | Title bar and tabs, toolbar, status bar, operation banner, left panel, right panel with the changed-files trees and the composition bar | `components/{panels,TitleBar,Toolbar,StatusBar,RebaseBanner}` |
| `gitaverse-ui-diff` | Unified and split diff, word highlights, hunk and line staging, the 3-pane merge tool | `components/diff` |
| `gitaverse-ui-overlays` | Command palette, context and drop menus, start and loading screens, toasts, every dialog | `components/{overlays,modals}` |
| `gitaverse-ui-imagination` | Imagination, the sketchbook tab of a repository: gallery of drawings and ideas, the canvas editor (brushes, layers, pan, zoom, rotation, symmetry), pen pressure on X11; files in the committed `.imagination/` folder ([imagination.md](imagination.md); Rust addition) | none |
| `gitaverse-desktop` | The `gitaverse` binary: window, tabs, keyboard dispatch, core lifecycle, folder picker, recent list, dropped folders, command-line paths, `--smoke-test`, `--dump-a11y` | `App.tsx`, `main.tsx` and the window half of `electron/main.ts` |

Imagination's Pen popover shows whether the pen's pressure arrives, so a flat line can be told from a broken pipeline: a live reading (`pressure 0.42 -> 0.42 after curve`, raw and after the curve), a test strip to press on with the pen (bars for the raw and the curved pressure and the peak of the press; a press there never draws), a sparkline of the last stroke's pressures with dots where a value was filled in or simulated, and a "Last stroke" line (`142 events: 138 pen, 4 filled, 0 simulated; pressure 0.08-0.86 before the curve, in fine steps`; it ends with `in 256 steps only` when every pen pressure of the stroke sat on one of the 256 steps of an 8-bit reading, and with neither when the stroke cannot tell). With a tablet present and simulated or hardly changing pressure it adds the hint to check the Wacom driver and its Tip Feel. `GITAVERSE_PEN_TRACE=<file.csv>` records every tablet event and every pointer event the stroke saw (columns `t,source,type,subtype,x,y,scale,pressure,matched,used,tablet,nsevent`; the last two are the two pressures of a macOS tablet point), and `cargo run -p gitaverse-ui-imagination --example pen_replay -- <file.csv> <outdir>` reproduces it.

Only `gitaverse-ui-theme`, the view crates (the four above and `gitaverse-ui-imagination`) and `gitaverse-desktop` depend on GPUI; the view model and the backend are tested without a window.

## What the app covers

| Area | In the UI |
|---|---|
| Window | Repository tabs (repo, folder, Imagination, loading and start kinds), profile button and editor, toolbar with Undo/Redo, Fetch, Pull (with modes), Push, Branch, Stash, Pop and Terminal, the command-palette trigger, status bar with operation progress and Cancel, theme cycling |
| Graph ("Universe") | Time runs left → right with one lane per branch. Commits are stars sized by lines, files or uniformly. Edges glow. Hovering a commit highlights its ancestors and descendants and shows a tooltip. Also: search with a match count, Focus HEAD, hide/solo per lane, Ctrl+wheel zoom anchored on the pointer, drag to pan, a working-changes node, stash diamonds, tag/remote/branch pills, month ticks, and "Load older" |
| Lanes | Double-click to checkout. Drag a lane onto another for fast-forward, merge, rebase, interactive rebase or a PR. Right-click for the branch menu. Lanes also show a PR badge with CI status and a "1 conflict" badge |
| Left panel | Local branches in folders, remotes, pull requests, tags, stashes (pop and drop), worktrees and submodules, with a filter, collapsible sections and per-branch hide/solo |
| Right panel | Four modes. Commit details: SHA copy, signature, co-authors, churn star, parents, cherry-pick, revert, branch here, a "more" menu, and the changed files as a tree (or a flat list) with the composition bar (see "Changed files" below). Working changes: the unstaged and staged files as two trees under one composition bar, stage and unstage, discard, partial state, and a commit form with a 72-column guide, amend (with a pushed-HEAD warning), skip hooks, signing, pre-commit hook running and failed states, and Commit & push. Conflict summary. Pull request #42: checks, reviewers, conversation and squash-merge |
| Diff | Unified and split views, word-level highlights, Stage/Unstage per hunk, Discard per hunk, line selection with "Stage lines", whitespace toggle, history and external-tool actions |
| Merge tool | Current, Base (optional) and Incoming panes with one checkbox per conflict, Take main/theirs, an output pane with conflict markers, and Mark resolved |
| Rebase | Banner with "Open merge tool", Skip, Abort and Continue. Continue stays disabled until the conflict is resolved |
| Dialogs | Confirm with an undo hint, interactive rebase (drag to reorder, P/R/S/F/E/D keys, result preview), force push with lease, push to a new upstream, reset soft/mixed/hard listing the commits that leave the branch, checkout with local changes (stash or bring along), create branch, keyboard shortcuts, clone (providers, shallow, single-branch, blobless, sparse, progress), create PR (target picker, conflict warning, draft), initialize git repository (see "Folders without git" below) |
| Feedback | Toasts with Undo, errors that stay until closed and offer fix actions, at most four at a time |
| Themes | Dark (starfield), light and high contrast, all from the same tokens |

## Changed files

The changed files of the selected commit, and the working copy's unstaged and staged files, show as a tree with a composition bar above it (board A of the change map; Rust addition). It needs only git: line counts come from the core's diff summary.

- **Layout.** In commit details, the header and any folded commits sit in a top region that scrolls on its own (at most half the panel). Below it: "N changed files" with the List/Tree toggle, the composition bar, a filter box and the tree, which fills the rest. Working changes show one bar and one filter above the Unstaged and the Staged trees; each tree takes the height of its rows while both fit, and they shrink in proportion when they do not.
- **The tree** groups files by crate or package (`crates/<name>/`, `packages/`, `apps/`, `libs/`, `cmd/`), then folder, then file. Single-child folder chains are compacted (`src/store`). Each row shows `+`/`−` counts and a small bar scaled to the largest row; groups show their file count and the sums of their files. Badges: `NEW`, `deleted`, `renamed` (with the old path in its name), `copied`, `binary`, `untracked` and `not counted`. Groups start open when the change has at most 200 files, else collapsed to its packages; Left and Right, a click, or revealing the selected file change that. "List" (the toggle) shows the commit's files flat, sorted by path.
- **Tests under code** (a chip on the bar, saved as `ui.diffTestsNested`, on by default) shows a Rust test file right after the code it tests, in a "Tests of store.rs" group: `src/x/tests.rs`, `src/x/tests/*.rs`, `src/x/tests_*.rs` and `src/x_tests.rs` go under `src/x.rs` (or `src/x/mod.rs`); `crates/c/tests/foo.rs` goes under `crates/c/src/foo.rs`. A test whose code is not part of the change stays where it is.
- **The filter** matches part of the path (case-insensitive), or `layer:<name>`, `kind:code|test|docs`, `package:<name>` (`package:-` for files outside packages). Groups above a match open.
- **The composition bar** splits the change's added lines (deleted lines when nothing was added, and it says so) by **Layer**, **Code vs tests** or **Crate** (the six largest, then "Others"). Each segment is a button: a click shows only its files in the tree, a second click shows everything again. The legend names every segment with its share. Files whose lines were not counted are reported ("2 files not counted"), never guessed. On the working copy, a scope control picks All, Staged or Unstaged.
- **Layers** come from the `ui.diffLayers` setting (profile or repository: `[{"name": "UI", "patterns": ["crates/*-ui-*/**"]}, ...]`, first match wins, at most 16 layers of 32 patterns). Empty means the built-in layers, which map every crate of this workspace: UI (`gitaverse-ui-*`), API + ports, Core (`app-*`, `application`, kernel, domain, graph, patch, change-map, code-evidence), Adapters (`adapter-*`, the `git-*` engine crates, hosting-common), Tooling (xtask, testing, test-support, application-testing, git-fixtures, desktop, host, cli, the workspace files) and Docs. Other repositories see mostly "Other" until they set it; an invalid value falls back to the built-in layers with a toast. The demo repository has layers of its own.
- **Untracked files** are counted from disk: at most 500 per refresh, each up to 512 KiB, binary files skipped; counts are kept by modification time and size, so a refresh rereads only what changed. The others show "not counted".
- **Keyboard.** The tree is one tab stop. Up and Down move the cursor, Left closes a group or goes to its parent, Right opens a group or goes to its first child, Home and End jump, Enter or Space opens the file or toggles the group. Other keys (`s`, `u`) still reach the window.
- **Cost.** The tree is grouped only when the files change and laid out only when the files, the grouping, the expansion or the filter change; hovering and selecting reuse it. Only the visible rows are built (a 5,000-file commit draws about a screenful). The bar is computed only when its files, split or layers change.

## Analyse with Claude

Boards B, C and D of the change map (Rust addition, ADR-0007) are tabs of the bottom pane next to the diff: **Diff**, **Impact**, **Gained / lost** and **Review tour**. The pane head also holds **Analyse with Claude**, the settings button and one live region that says what the analysis is doing.

- **Backends.** The request goes to Claude in one of two ways (`analysis.backend`): **Claude Code** (the default) runs the Claude Code CLI on this computer (`claude -p`) with the user's own Claude Code login, no API key; **Anthropic API key** calls the Messages API with a key from `ANTHROPIC_API_KEY` or the keychain. With Claude Code there is no exact token count (the estimate stays local), the run is capped at the confirmation threshold (or at the confirmed estimate when that is higher), and the cost shown is the one Claude Code reports, which a subscription may cover. The CLI runs with no tools, no MCP servers, no settings, no saved session, in a private temporary folder (so no repository `CLAUDE.md` applies), and never sees `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN`.
- **Sending.** Analyse prepares the selected commit, or the working copy's side of the selected file (unstaged by default), locally: which files go (their hunks only), which never do and why, the estimated input tokens, the output range (thinking included) and the cost range. The first time per repository, and again when the model or effort changes, the size more than doubles, the backend changes, the estimate passes "Confirm when the estimate is above", the price is unknown or "Always confirm" is on, the **"Send this change to Claude?"** dialog shows all of it, starting with how it is sent (Claude Code with its spending cap, or the API key), with "Why you are seeing this again" and the number of new files. Files can be unchecked (and generated or oversized files checked); binary, ignored, secret-looking and submodule files are listed as never sent, with the rule and line of a content hit (never the text). "Preview exact prompt" shows the prompt that will be sent, read-only. Nothing is sent before Analyse; the button is disabled while a run is prepared or sent, and Cancel after sending says the request may still be charged.
- **Impact.** Changed files in columns by layer (API + ports, Core, Adapters, UI, Tooling, Docs, Other) with their changed symbols; links between them from the evidence, solid when parsed and thin, dashed and marked `≈` when approximate; unchanged code a text match found as dashed "candidate" nodes. A click on a file reveals it in the diff; a click on a candidate opens a popover with its path and line, what matched, "candidate: text match" and "Copy path:line" (it is not in the diff, so nothing is selected). "Chains of effect" beside the map are Claude's cause-to-effect steps; choosing one highlights its files, a step reveals its link. At most 80 files and 200 links are drawn ("N more files and M links not shown"); the "Impact list" below the chains lists everything, drawn or not.
- **Gained / lost.** The verdict first, shown as "AI opinion: medium risk" beside what the code says (removed public symbols, hunks the tour does not cover, the share of approximate evidence, unchanged-code candidates). Then Gained, Lost (with "Replaced by"), Changed (before and after) and Needs a human look, each with buttons for the evidence it cites; review items have "Looks right" and "Open issue" marks, never pressed until you press them, kept with the result. "Removed public symbols" is listed from the code, marking those the model did not mention. "Copy as PR notes" copies the board as Markdown with every model text escaped (no links, HTML, headings or mentions).
- **Review tour.** Chapters on the left (read, skim (collapsed until opened), skip (listed only)) with the automatic "Not covered by the tour" last; the current step's hunk on the right with its lines highlighted, the note pinned below them, the question for the reviewer and "Step N of M". Previous and Next are the main controls; with the tour focused, `[` and `]` (also `p` and `n`) do the same. The tour selects each step's file, so its hunk is the diff's.
- **Confidence.** A claim whose evidence is heuristic or guessed shows "approximate"; one resting only on guesses shows "Based only on guessed evidence".
- **Footer.** "Answered by claude-opus-5-5 via Claude Code" (or "via the Anthropic API"; "Fallback model: X answered"), the tokens (with "exactly counted N input tokens" on the API backend), the cost "reported by Claude Code (may be covered by your subscription)" or labelled "estimate" (or "unknown"), "N claims dropped (cited unknown or unsuitable evidence)", and one "Coverage:" line per cut (the dependent search's limits, files left out over the token limit or as too large, symbols or links truncated, long texts shortened), naming the files it concerns.
- **Status cards** stand in for a board without a result: what the board will show and the privacy promise; preparing; review in the dialog; running (the phase and Cancel); and the failures: add an API key, "Claude Code CLI not found" (install guidance), "Log in to Claude Code" (run `claude` and log in), turned off, cut off (the real cost and "Retry at lower effort", which lowers `analysis.effort` one level and asks again), declined (its category), not reached ("may have been charged" when a timeout came after sending), too large, and "Not sent: a secret was found" (its source and rule, never the text). Cut-off, declined and too-large runs offer "Re-run excluding" the largest file.
- **Cached results.** A commit's earlier result shows as soon as the commit is selected (a pointer read, no git work, nothing sent). The working copy's is looked up only when a board tab opens or Analyse is pressed, after 500 ms, never on file-watcher events; while a reload runs, the previous result stays.
- **"Claude analysis settings"** (the settings button, the palette, "Add an API key"): the backend (**Claude Code (your login)** or **Anthropic API key**). For Claude Code, the CLI's status: found or not (with install guidance), its version and whether it is logged in, checked when the dialog opens and with **Check** (it runs `claude --version` and `claude auth status`; nothing is sent). For the API key only: where the key comes from ("Using ANTHROPIC_API_KEY", "Stored in Secret Service", or no key), never the key; a masked API key field with Save (disabled with the reason when there is no keychain: set `ANTHROPIC_API_KEY` instead) and Clear; the model; the effort; "Always confirm before sending"; "Confirm when the estimate is above"; "Enable for all repositories" and "Enable for this repository"; and "Clear analysis cache". Turning analysis off offers to delete the cached analyses.
- **The demo** shows all three boards offline from a hand-written analysis of its changes; it needs no key and calls nothing.

## Profile and git identity

The title bar's profile button shows the active profile: its display name and an avatar with its initials, coloured like the profile's own commits in the graph. An amber dot after the name, and the button's name ("…, git name and email not set, edit profile"), say that the profile's git name or email is missing. Before the profile is read (or in the demo) the button says "Profile". A click, Enter or Space opens **"Profile and git identity"**; in the demo it says that profiles are not available there.

- **Fields.** An avatar preview that follows the display name as it is typed; "Display name" (required, at most 100 characters); under "Git identity": "Name (user.name)" and "Email (user.email)"; under "SSH key": "Key in ~/.ssh", "Private key" and "Public key (.pub)", each path with its own "Browse…" button; under "Signing": "Signing key" (None, This SSH key, A GPG key) and, for a GPG key, "GPG key id (user.signingkey)"; and the check box "Use this identity for git (writes your global git config)". The title and the buttons stay in place; the fields between them scroll when the window is short, and whatever takes the focus (a field, a picker, a "Browse…" button, the check box) or shows an error scrolls into view, as does the GPG key id when "A GPG key" is chosen. Save (or Enter in a field) saves; Cancel, Escape or a click beside the dialog discards the draft. A refused save shows its reason under the field it concerns, which takes the focus; errors of the sync itself show under the check box. Saving says "Profile saved" (or "… and written to your global git config"); it is not undoable, since it is not repository state.
- **SSH key and signing.** The private key and the public key are two separate fields, so each half is chosen on its own:
  - "Key in ~/.ssh" lists the keys found in `~/.ssh` (`id_ed25519 · ed25519 · alex@example.com`, with "· public key only" when there is no private key next to the `.pub`). Picking one fills both fields; "None" clears them; "Other files" shows while the fields name files that are not in the list. While it loads it says "Looking for keys in ~/.ssh…"; with none it says how to make one (`ssh-keygen -t ed25519`).
  - "Browse…" opens the system **file** picker (never a folder picker), for one file, titled "Choose your SSH private key" or "Choose your SSH public key (.pub)". It starts in the folder of the field's file, else in `~/.ssh`, else in the home folder. On Linux Gitaverse asks the file chooser portal itself, so the picker opens directly in `~/.ssh` even though it is a hidden folder, and the public key's picker shows only `.pub` files at first ("SSH public keys (.pub)", with "All files" as the other choice); on macOS and Windows it opens where the system chooses. Cancel changes nothing. When no picker can open (no portal), the field says "Gitaverse could not open a file picker on this desktop. Type the path instead." and the reason goes to the log.
  - The other half fills itself in: choosing `id_ed25519` as the private key fills the public key with `id_ed25519.pub` when that file sits next to it, and the other way round, with a status line saying so ("Filled the public key from the file next to it."). A field is only filled while it is empty or still holds what Gitaverse filled in; once you type in it, it is yours. Both fields stay editable. A profile saved with only the `.pub` gets its private key filled in this way when the editor opens. A pick in one field next to a value you chose or typed in the other checks both at once, so two halves of different keys are reported right away.
  - Checks, shown under the field: no file at the path; a folder; a `.pub` (or a public key) in the private key field; a private key in the public key field; a file that is not an SSH key; a relative path ("Enter the full path, starting with / or ~/."); and, for an OpenSSH private key, a public key that belongs to another key ("This public key does not belong to the private key above."). The public key may also be a public key line (`ssh-ed25519 AAAA…`, optionally `key::`). They run when the editor opens (for the saved key), after each Browse or list pick (as notes) and again on Save, where a problem stops the save and takes the focus while "Signing key" is "This SSH key"; with None or a GPG key a missing key file does not stop the save. A key that is found shows its file name under the field ("Private key found: id_ed25519.", "id_ed25519.pub · ssh-ed25519 · alex@example.com"), since a long path may hide it in the field. `~/` in a saved key becomes the full path when the editor opens, and every path is saved in full, so git never depends on `~`.
  - What each half is for: the private key stays on this computer and git signs with it; the public key (`.pub`) is the one you add to GitHub, GitLab or your server. Push and fetch over SSH still log in through your SSH agent and `~/.ssh/config`; the profile's key does not change that.
  - "Signing key" says exactly what saving writes, in a line under it ("Writes user.signingkey = /home/alex/.ssh/id_ed25519.pub and gpg.format = ssh."). For an SSH key, `user.signingkey` is the `.pub` path when the private key is unset or sits next to it (`<private>.pub`), else the private key path, else `key::` and the public key line; and `gpg.format` is set to `ssh`. For a GPG key it is the key id, and a `gpg.format` of `ssh` is removed (any other value, such as `x509`, is left). None removes `user.signingkey` and leaves `gpg.format` alone. With the sync off the line says the git config is not changed. With a key chosen, a second line says that git signs commits only when `commit.gpgsign` is true, which saving does not change (`git config --global commit.gpgsign true` turns it on; Gitaverse's own commits follow it too). With None while an SSH key is filled in, it says the key is saved but not used.
- **What the check box does.** On, Gitaverse writes `user.name`, `user.email`, `user.signingkey` and, for an SSH key, `gpg.format` to the global git config (`~/.gitconfig`, or the XDG file git uses), so commits from Gitaverse, the command line, IDEs and hooks all use the profile's identity; signing with None removes `user.signingkey`. It needs a name and an email. Off, the global config is left as it is and the dialog shows what git uses instead (the global name and email, or that git will refuse to commit until they are set). Gitaverse never passes an identity to a single commit (no `--author`, no `-c user.*`, no `GIT_AUTHOR_*`).
- **Which identity a commit gets**, highest first: the worktree config (`config.worktree`); the repository's own config (`.git/config` and its includes); the global config (including its `include`/`includeIf` files), which is what the profile writes; the system config. `GIT_AUTHOR_*` and `GIT_COMMITTER_*` are never inherited from the environment. When the active repository's own config sets a name or email, the dialog says that it wins there ("In shop, commits use … from the repository's own config.").
- **First run.** The first profile is seeded from the global git config: its display name is `user.name` (else "Default"), its identity the global name, email and signing key, and the sync is on when a name and an email were found, so nothing changes for an existing setup. The signing key goes to the SSH key fields when `gpg.format` is `ssh` or it looks like an SSH key (a public key line, a `.pub` or another path), else it is the GPG key id; a long literal SSH key (up to 8192 characters) is kept. A profile that was seeded before this existed and never edited ("Default", no identity, sync off) adopts the global identity once in the same way. Seeding writes nothing to the git config.
- **Profiles saved before this change** had one "Signing key" value. On the first launch it is split once into the new fields: a public key line or a `.pub` path becomes the public key and a path the private key, both signing with SSH; anything else (a key id, a fingerprint, an email) stays the GPG key id. What git gets stays the same (a bare public key line gains `key::`, which means the same to git). Nothing is written to git until the next save, which then also writes `gpg.format = ssh` for an SSH key. The profiles file moves to version 2; an older Gitaverse then says the file was written by a newer version and leaves it alone instead of resetting it.
- **Not yet.** The avatar cannot be edited (initials from the display name, colour from the email); there is one profile, and switching or creating profiles is not offered (the `profiles.*` API exists for it); an identity that only lives in a file included from `~/.gitconfig` is not seeded, so set it in the editor. The profile's private key is not used for push and fetch (that would mean setting `GIT_SSH_COMMAND` for network git calls, which needs a security review); a key cannot be created from the dialog, nor the public key copied; the Linux file picker is not tied to the window (no modal parent).

## Reopening where you left off

Gitaverse reopens the way you left it, after a quit, a crash or an update (F-020).

- **What comes back.** Every tab, in the same order, with the same tab active: repositories, folders without git, Imagination tabs, new tabs and the demo. Each repository tab keeps its selected commit (or the working changes), the selected file, the bottom pane's board (Diff, Impact, Gained / lost, Review tour), the graph search and an unsent commit message (summary, description, Amend). Each Imagination tab keeps its drawing, its page, its zoom, rotation and pan (or the gallery). The window keeps its size, position, maximized or full-screen state and screen, and the layout: the theme, the side panels, unified or split diff, the whitespace toggle, the changed files as a tree or a list, the graph's zoom, what star sizes follow and which left-panel sections are collapsed.
- **How it reopens.** All the tabs appear at once, the repositories and folders still loading under their names. The active tab's folder opens first, then the others one at a time. The window opens where it was, on the same screen when it is still connected; on another screen when the saved place is on one; otherwise centred on the main screen with its saved size (never smaller than 960 × 600, never larger than the screen). On Wayland the position is the compositor's; the size and the maximized or full-screen state still apply.
- **When something changed.** A tab whose folder no longer exists is skipped, and one notice names every tab that was not reopened ("2 tabs were not reopened: shop and notes. Their folders no longer exist."). A saved folder that has become a repository opens as a repository tab, and a repository that lost its `.git` opens as a folder tab, without asking again about the home folder or a disk root. A selected commit that is gone selects the working changes; a file that is gone is replaced as on a refresh. A drawing that is gone leaves its Imagination tab in the gallery with the open error.
- **Command-line and dropped folders** open in addition to the reopened tabs. A folder that is already among them switches to its tab (even while it is still loading) instead of opening twice.
- **When it is saved.** Half a second after a change (a long drag saves about twice a second), and on quit. Closing the last window keeps its tabs: closing the window is not closing the tabs. Nothing is saved while the tabs are still reopening; once they have, whatever differs from what was read (a command-line folder, a tab that changed kind or was not reopened, the window's bounds) is saved half a second later, and a reopening that changed nothing writes nothing. A change that alters nothing saved (hovering, for example) writes nothing either. When the tabs document cannot be written (one written by a newer build, for example), the window document is still saved, and the other way round.
- **Where it is kept.** In the core's app state, next to the recent list: `appstate/tabs.json` (the tabs, the active tab and each tab's view) and `appstate/window.json` (the bounds and the layout), under `<app data>/state/` (`~/.config/gitaverse` on Linux, `~/Library/Application Support/gitaverse` on macOS, `%APPDATA%\gitaverse` on Windows). Each write goes to a temporary file that is renamed over the old one, so a crash leaves the old file or the new one. The tabs document is version 2; a version 1 file from an older build is upgraded once and kept beside it as `tabs.v1.bak.json`. An older build that sees version 2 leaves it alone, so going back and forth between builds never loses the session. Nothing leaves the machine.
- **Turning it off.** `GITAVERSE_NO_RESTORE=1` starts with a new tab and the default window, and saves nothing. `--smoke-test`, `--dump-a11y` and the memory runs of `cargo xtask measure-memory` never read or write the session, so one run cannot change the next one's screens.
- **Not kept.** The graph's scroll position (a reopened repository scrolls to HEAD, as an opened one does), hidden and soloed lanes, open menus and dialogs, and Imagination's chosen tool. Reopening a repository moves it to the top of the recent list, as opening it does. A second Gitaverse window started while one runs reopens the same tabs, and the last one to save wins. Since nothing is saved while the tabs reopen, one folder that is slow to answer (a network mount, for example) holds back saving, also of tabs opened meanwhile, until it has opened or failed.

## What's new

After an update, Gitaverse shows what changed in a large dialog, "What's new in Gitaverse" (F-148). The notes are written for people who use the app, not for developers: each says in one or two plain sentences what you can now do and how (where to click, which key).

- **When it shows.** On launch, once the reopened tabs have loaded and the folders named on the command line have opened, Gitaverse compares the release notes built into the binary with what you saw when you last closed the dialog. The notes you have not seen show. A note you saw that was raised to a new revision since shows again with an "Updated" chip. When nothing is new, nothing shows.
- **First launch.** A first launch shows nothing and only notes the current notes. When there is nothing noted yet but Gitaverse was used before (recent repositories or saved tabs), the update is the one that brought this dialog, and it shows the latest notes (up to five of each kind from the newest update).
- **It waits.** It never covers a dialog, a confirmation (such as "Open your whole home folder?" for a folder on the command line), the palette or a sign-in prompt that is already open; it opens as soon as none is. A dialog or sign-in prompt that opens over it (Ctrl+/, Ctrl+Shift+O, git asking for a password) sends it back to waiting, so it opens again once that one closes.
- **The dialog.** 720 px wide and as tall as its list, up to 760 px or what the window allows, with a scrolling list and its scrollbar, a close button in its corner ("Close what's new") and a "Close" button. The notes are grouped by kind, always in the order New, Improved, Fixed (an empty group is left out); each group is a heading and a list named by it. Each note is a row: a small icon tile on the left (New in the accent colour, Improved in the added green, Fixed in the muted colour; decorative, since the heading says the kind), the title in semibold (with an "Updated" chip after it when it changed), its sentences below (bold only for button names and keys; on macOS a shortcut reads as Command keys, so **Ctrl+P** shows as ⌘P) and, where it helps, a link-style button that says where it goes: **See all shortcuts**, **Edit your profile**, **Open Imagination**, **Initialize git** or **Open analysis settings**. Each note is a list item named by its title and text ("Updated: …" first when it changed); each button is named by its label and then the note's title ("See all shortcuts: The shortcuts sheet is readable"). Every colour reads at 4.5:1 or more on the dialog in the dark, light and high-contrast themes.
- **Keys.** It takes the focus and keeps Tab inside it: Tab goes to the corner X, then each note's button in list order, then Close; when one takes the focus the list scrolls so its whole note and the focus ring around the button show. Up and Down scroll by a line, Page Up and Page Down by a page, Home and End to the ends, wherever the focus is in the dialog; each opening starts at the top. Enter or Space on a note's button runs it; Enter on the dialog itself, Escape, either close button and a click outside it close it.
- **A note's button** (the `show` setting in the notes file). It closes the dialog, noting what you saw exactly as Close does (the dialog does not come back when the feature's own dialog closes), then opens the feature: the shortcut sheet, the profile editor ("Profile and git identity"), Imagination for the active repository or folder, "Initialize git repository" for the active folder, or "Claude analysis settings". It shows only where it can act: Imagination needs a repository, folder or Imagination tab (on an Imagination tab it only closes the dialog), and "Initialize git repository" needs a folder tab or an Imagination tab without git (on the start screen it would ask for a folder first, so it is hidden there). A note gets a button only when it opens what the note is about: a note on something inside a drawing has none, since Imagination opens on its gallery. The palette's "What's new" brings the list back; closing a dialog opened from the palette gives the keys back to the window.
- **Closing it** notes what you saw. Quitting while it is open does not, so it shows again on the next launch.
- **The palette.** "What's new" (Commands) opens it any time: the notes shown at the last update when they are still in the release notes, otherwise the latest ones. Opening it from the palette notes nothing.
- **Where the notes come from.** [`crates/gitaverse-desktop/whats-new.md`](../../crates/gitaverse-desktop/whats-new.md), built into the binary with `include_str!` (Cargo rebuilds when it changes; editing `CHANGELOG.md` no longer rebuilds the desktop crate). `## ` sections name an update by month, newest first; each note is `### New: Title`, `### Improved: Title` or `### Fixed: Title`, then a one-line comment with its settings (`<!-- id: some-words; show: shortcuts; icon: bolt; rev: 2; platform: macos -->`) and one or two sentences. A note with `platform` (`linux`, `macos` or `windows`) shows only on that system; keys are written as on Linux and Windows. The rules are in the comment at the top of the file. The parser drops a note it cannot use (no id, an unknown kind or platform, before any section, a repeated id) and never fails; the lint (`lint_release_notes`) is strict and a desktop test runs it in the workspace tests, so `cargo xtask check` fails on a title over 60 characters, a text over 300 characters or over two sentences, a bad setting, an icon the theme does not have, or a developer term (backticks, crate, type or command names, links).
- **How notes are matched.** By their `id` (a hash of `note:<id>`, FNV-1a 64 bits), so rewording a note does not show it again. Raising its `rev` changes its content hash and shows it again, marked "Updated". An id is never changed once published.
- **The build.** `build.rs` in `gitaverse-desktop` now builds in only the commit and runs again when a commit, pull or checkout moves `HEAD` (it watches `HEAD`, its reflog, the branch and `packed-refs`, so packed refs after `git gc` do not hide a new commit). A build without git (a source tarball) sets `GITAVERSE_BUILD_COMMIT` to the commit; without it the build is told apart by a hash of its release notes. git is asked only when the source tree is the top of its repository, so a tarball unpacked inside another repository does not take that one's commit.
- **From the old dialog.** Builds before this one showed raw `CHANGELOG.md` entries and noted hashes of their text. None of those hashes is a note's id, so if you saw the old dialog every note shows once (all as new, none as "Updated"); closing it notes the note ids only, and the next launch shows nothing. The saved record keeps its format. Running an older build after this one shows that build's changelog once more.
- **Where it is kept.** In the core's app state, beside the session: `appstate/whats-new.json` under `<app data>/state/`, with the build, when it was noted, every note's id and content hashes (as 16 hex digits) and the notes the dialog last listed. A file written by a newer build is left alone, and then nothing shows.
- **Turning it off.** It follows the session: `GITAVERSE_NO_RESTORE=1`, `--smoke-test`, `--dump-a11y` and the memory runs never open it by themselves and never write the record. The demo window (without the core) never opens it by itself; the palette entry still works there.

## Folders without git

Any folder opens, not only repositories. A folder that is not a git repository opens in a **folder tab**, marked with a folder glyph in the tab strip (dropped folders, the folder picker, paths on the command line and the recent list all work this way). Opening the same folder again switches to its tab, and the folder is remembered in the recent list like a repository. Before opening your home folder or the root of a disk, Gitaverse asks first ("Open your whole home folder?"), since Imagination would save drawings in it.

A folder tab has no repository, so it hides everything that needs git: Fetch, Pull, Push, Branch, Stash, Pop, Undo and Redo, the commit graph, the left panel, the changed files, the commit form and the details. The repository's keyboard shortcuts (Ctrl+B, Ctrl+Z, Ctrl+Enter, ...) do nothing there; the window-wide ones (the palette, tabs, opening folders) still work.

- **Toolbar.** An amber **Initialize git** button, **Imagination**, **Terminal** (opens the platform terminal in the folder) and the palette.
- **Folder home**, in place of the graph: the line `<path> · not a git repository` and three cards. **Imagination** says how many drawings the folder's `.imagination/` holds and when one was last saved, shows up to three thumbnails and opens the sketchbook ("Open sketchbook"). **Initialize git** opens the dialog below. **Files here** counts the files and folders at the top level and opens the folder in the system file browser ("Reveal folder"). While the folder is read the home says "Reading the folder…"; if it cannot be read it says why and the cards stay.
- **Status bar.** The path, an amber "● Not a git repository" and an **Initialize…** link.
- **Palette.** "Initialize git repository" (in a folder tab, its Imagination tab and on the start screen).
- **Coming back to the window** reads the folder again: new drawings show up, and a folder that got a `.git` in the meantime (for example `git init` in a terminal) turns into a repository tab in place.

### Repositories in the folder

Under the three cards, the folder home lists the git repositories found below the folder (F-195; Rust addition). When at least one is found the column is top-aligned so the list has room.

- **What is listed.** Ordinary repositories, linked worktrees (marked "worktree of shop/api", the main repository's path inside the folder, or its full path when the main repository is elsewhere), submodule checkouts found outside their repository, and bare repositories (a "bare" chip; they have no working folder, so Open says so instead of opening them). A repository reached through a symbolic link carries a "link" chip.
- **How the folder is scanned.** Breadth first, so near repositories come first, and in the same order every time:
  - **Depth and budgets.** 5 levels below the folder, at most 20,000 folders read and 500 repositories listed. **Scan deeper** adds 3 levels (at most 32) and multiplies the folder budget by 5 (at most 200,000).
  - **A repository ends the search below it**, so `node_modules` or `target` inside one cost nothing.
  - **Skipped:** `.git`, `node_modules`, `target`, `__pycache__`, `site-packages`, `venv`, `Pods`, `DerivedData`, `bower_components`, hidden folders, names ending in `.app`, `.framework`, `.bundle` or `.photoslibrary`, and `Library` directly under the home folder.
  - **Links** are never followed. A link whose target is a repository is listed, only within the levels searched; when the scan also reaches the real folder, only the real folder is listed.
  - **Folders that cannot be read** are counted ("3 folders could not be read") and the scan goes on.
  - **The home folder and the root of a disk** are not scanned by themselves: the home says "Gitaverse does not search your whole home folder by itself." with **Scan for repositories…**.
- **The header line** (a live region) says "Looking for repositories… 340 folders read" with **Stop** while the scan runs, then "12 found", with "scan stopped", "searched 5 levels" (**Scan deeper**), "scan stopped after 20,000 folders" (**Scan deeper**), "the list stops at 500" or "3 folders could not be read" when they apply. A failure shows "Could not look for repositories: <reason>" with **Try again**. On the right: a filter (only above 8 rows; it matches the path and the branch), a **Scan again** button and **Open all** (**Open selected (3)** when rows are ticked). The status bar of the tab adds "· 12 repositories".
- **A row** shows the path (parent folders faint), a chip for its kind, the branch (or "(detached a1b2c3d)", "(no commits yet)"), "↑2 ↓1" with an upstream, "● 3 changed" or "clean" ("merge in progress" and the like when an operation is unfinished, "3+ changed" when the list was cut), the last commit's summary and age (its author and date in the tooltip) and an "open" chip when a tab shows it. While a summary loads the row says "reading…"; one that failed says "could not be read", with the reason in the tooltip. The summaries of the first 200 rows load at once, 16 at a time and four repositories at once; further rows load as the list scrolls or when the filter shows them.
- **Opening.** A click or Enter opens the repository in a new tab and makes it the active tab (or shows its tab when it is open already). **Open all** or **Open selected** adds placeholder tabs at once and opens the folders one at a time; the folder tab stays in front, and one toast at the end says how many opened and which were left out. More than 8 asks first ("Open 23 repositories in tabs?"), and it never takes the window past 100 tabs (the toast counts the rest as left out). Repositories that have a tab already and bare ones are left out.
- **Keys.** The list is one tab stop. Up, Down, Home, End, Page Up and Page Down move the cursor, Enter opens, Space selects, Ctrl+A (Cmd+A on a Mac) selects every visible row, Escape selects none, Shift+F10 opens the row's menu (so does a right click or the row's "…" button): Open, Open in terminal, Reveal in file browser and Copy path.
- **When it refreshes.** The scan starts when the tab first shows. Coming back to the tab or the window reloads the summaries (at most every 5 seconds) and scans again when the last scan is older than 60 seconds or the folder's top-level folder count changed; a change in an open repository reloads its row. A scan you stopped is not restarted.
- **Restart.** Nothing new is saved: the folder tab comes back as before and scans again. The filter and the selection are not remembered; repositories opened from the list come back as ordinary repository tabs.

The core serves it through `folders.scan` and `folders.repos` (progress arrives as `folders.scanProgress`), so every client of the core's API gets the same scan.

### Initialize git repository

The dialog opens from the toolbar, the folder home, the status bar, the palette, the History panel of the folder's Imagination tab, and the start screen's **Init new** card (which first asks for a folder). Its fields:

- **Folder**: the path, read-only.
- **Default branch**: `main` unless changed. A name git would refuse (spaces, `..`, `~ ^ : ? * [ \`, ...) is reported under the field before anything runs.
- **.gitignore**: none, or one of the built-in templates (Node, Rust, Python, macOS, ...).
- **Add a README.md** (on): a README titled with the folder's name.
- **Add a licence** (off), with a licence picker (MIT unless changed; picking a licence turns this on).
- **Make a first commit (as <name>)** (on): the name is the one git will use, from your global git config or your profile. When git does not know your name and email yet, the label says "(needs your git name and email)" instead.

**Initialize** (or Enter in the branch field) creates the repository with the core's `init.create`; Cancel or Escape closes the dialog. While it runs, both buttons are disabled. An error (git missing, permission denied, an invalid branch name) shows in the dialog and the tab stays a folder tab. On success the same tab turns into the repository's tab, at the same place in the tab strip, and "Initialized a git repository in <folder>" is shown. With **Make a first commit**, everything in the folder is staged and committed as "Initial commit" through the ordinary staging and commit; when git does not know your name and email yet, the commit is skipped and a message offers **Edit profile** (the profile editor sets them). Files that already exist (a README, a licence, a `.gitignore`) are left as they are. The folder's Imagination tab, if it is open, gets the drawings' history from then on.

In the demo (no core) **Init new** only says what it would do.

## Real repositories

### How a repository becomes the "Universe"

`gitaverse-ui-repo` (`layout.rs`, the port of `electron/repo/layout.ts`) turns the core's commits (`commits.search` over all refs except Gitaverse's own, notes and `git maintenance` prefetch refs, newest 600 first, then 1,000 more per "Load older"), refs and status into the view model:

- **Lanes.** Each branch claims its first-parent chain from its tip. Primary branches (`main`, `master`, `trunk`, `develop`, `dev`) claim first, so the trunk keeps its history whatever is checked out. Then come the checked-out branch, other local branches by recency (up to 16) and remote-only branches (up to 8). Branches past the budget share up to four rows of their own ("more branches" rows, after the remote-only lanes), named after their branches without the folder they share (`pkg-1, pkg-2, pkg-3` for `origin/dependabot/pkg-1`, ...; past three `a, b, c +2`), in the colour of the first, second line "3 more remote branches", with a pill on each tip; they are never folded, merged or not.
- **Pills.** A branch whose tip another lane already owns appears as a pill on that commit.
- **The checked-out branch always has a lane,** because it carries the working-changes node. Detached HEAD gets its own lane too.
- **Merged work.** Commits that no branch reaches by first parents belong to branches that were merged (and whose branch is gone), or to history that only a tag or a stash keeps. Merged work is folded into the merge commit that brought it in (`gitaverse_ui_model::fold`, once per snapshot in the layout): it leaves the graph and the columns close up, so no gap remains. The merge shows a chip with the branch name recovered from its message, the number of commits and, once known, the lines the merge changed, for example `feature/x · 3 commits · +120 −14`. The name is read from the messages git and the hosting services write (first line only):

  | Merge message | Name shown |
  |---|---|
  | `Merge branch 'X'` (with ` into Y`, ` into 'Y'`, ` of <url>`) | `X` |
  | `Merge branches 'a', 'b' and 'c'` (an octopus merge) | each merged parent takes its own name |
  | `Merge remote-tracking branch 'origin/X'`, `Merge remote branch 'origin/X'` | `X` |
  | `Merge tag 'v1.2'` | `tag v1.2` |
  | `Merge pull request #N from owner/X` (GitHub; also `owner:X`) | `#N X` |
  | `Merge pull request #N in PROJ/repo from X to Y` (Bitbucket Server) | `#N X` |
  | `Merge pull request 'Title' (#N) from X into Y` (Gitea, Forgejo) | `#N X` |
  | `Merged in X (pull request #N)` (Bitbucket Cloud) | `#N X` |
  | `Merged PR N: Title` (Azure DevOps) | `#N Title` |
  | `Merge "Title"` (Gerrit) | `"Title"` |
  | `Merge X into Y`, `Merge X` (a single word, written by hand) | `X` |
  | any other message ending in ` (#N)` (a squash-style title) | `#N Title` |

  When the message names nothing, the chip says where the work was merged: `merged into main · 2 commits` (the merge's lane). A branch merged into another merged branch goes with it into the outer merge. Live branches keep their lanes, and a squash merge has no merge commit to fold into. History no merge commit reaches stays on a row named after what keeps it: the branch a stash message names (`WIP on feature/x:` gives `feature/x`, second line "kept by a stash"), a tag (`tag v0-spike`, "tagged, not on a branch"), or, when nothing in the snapshot names it (a `refs/pull/*` or `refs/original/*` ref), `not on a branch · a10148a` (the tip's short SHA).
- **Show merged work** (command palette, saved as the `ui.showMergedWork` setting, off by default) brings the rows back: up to four, each named after the work on it (`feature/a, fix/b +2`; a merge whose message names nothing reads `merged into main · 2e0d204`, its lane and short SHA), second line "merged" (`merged · 3 branches`) or "not on a branch". Their lane menu offers to fold them again and copies every name on the row.
- **Colours** are stable per branch name. Trunk branches have fixed colours.
- **A ref or HEAD change reloads the whole snapshot** (refs, status, undo journal and the loaded commits); it is not loaded incrementally. Measured on 2026-10-30 (release build, a commit, two checkouts, a branch, an amend and a reset per run): 10 to 12 git processes per change; the history's `git log --date-order` took 5 to 29 ms at 1,000 commits, about 95 ms at 100,000 and 1.17 s at 1,000,000 (about 95% of that refresh's git time). An incremental `git log --date-order <new tips> ^<old tips>` costs the same (60 ms against 60 ms at 100k, 1.19 s against 1.17 s at 1M): git's ordered walk first explores down to the oldest tip, an old tag included, whatever is excluded. Only an unordered walk (under 10 ms) with the commits ordered and spliced in the app would save time, and only at the 1M scale, so it was not built.
- **Excluded commits.** Stash commits (`refs/stash` and its index and untracked commits) are not history; stashes appear as markers on their base commit. Neither are `git notes` (`refs/notes/*`) nor the prefetch refs `git maintenance` writes (`refs/prefetch/*`).

### The branch bar

The column left of the graph lists the lanes the graph shows, under the heading "Branches". Each row has the lane's colour bar (the colour of its stars and edges), a kind icon (a local branch, a remote-only branch, merged work, a tag, "more branches", detached HEAD), replaced by the HEAD pill on the checked-out lane, the name (its folder prefix faint, cut with an ellipsis when long; a shared row's list of names is drawn plain), and a second line (ahead and behind, "remote only", or what a shared row holds: "merged · 3 branches", "3 more remote branches"). On a row of merged history shared by several chains, each chain's name also shows as a pill above its newest commit in the graph, and the details header names the selected commit's own chain. Hovering a row shows the full name (every branch of a shared row, one per line), the second line and what a click, a double-click and a drag do. The selected lane (the selected commit's lane, or HEAD's for the working changes) keeps a highlighted row with a coloured edge, and a faint band in its colour across the graph, whatever the mouse does. For screen readers the bar is a list, "Branch lanes", whose rows are named after their branch, report their place, describe the second line and the other names, and mark the selected lane. Rows of merged work and of branches without a lane cannot be dragged nor take a drop; the menu of a "more branches" row, and of a merged row with several chains, goes to each of its branches.

### Moving around the graph

From anywhere in the window (not while typing in a field, nor with a dialog, a menu or the palette open):

| Keys | Does |
|---|---|
| J / K, ↓ / ↑ | Lane below / above, only through the lanes the graph shows |
| H / L, ← / → | Back / forward in time along the lane |
| End, Shift+L | The selected branch's newest commit |
| Home, Shift+H | The selected branch's oldest loaded commit |
| Ctrl+End / Ctrl+Home | The newest / oldest loaded commit of the graph |
| Ctrl+G | **Go to branch…** (also while typing in a field) |
| Enter on a lane row | Its newest commit, as a click (it never commits the working changes) |

With the mouse: while the branches do not all fit, the wheel over the graph scrolls them (the bar follows) and Shift+wheel or a sideways scroll moves through time; when they all fit the wheel moves through time. The graph header's hint says which. Dragging the graph pans both ways like a map, the vertical scrollbar at the graph's right edge can be dragged, and a click on a lane row selects its newest commit and scrolls to it. Selecting a commit moves the graph vertically only when its lane is off screen (then it is centred); horizontally it still centres the commit.

**Go to branch…** (Ctrl+G, the palette entry "Go to branch…", or the hint in the empty diff pane) opens the palette listing "Branches" (local, the checked-out one first and marked `HEAD`, so Enter right away goes back to it), "Remote branches", "Tags" and "Merged work" (each fold by name, one whose merge message named nothing with its merge's short SHA, "merged into main · 2e0d204"; and while "Show merged work" is on each name of a merged row, which goes to that chain's own newest commit). Typing filters the list. Enter or a click goes there: a lane hidden by Hide, Solo or Focus HEAD is shown again (Solo and Focus HEAD turned off, the lane un-hidden), then its newest commit is selected and scrolled to. A branch without a lane of its own selects the commit it points at; merged work selects its merge and lists its folded commits. Ctrl+P switches the palette back to the commands; Escape closes it.

**Focus HEAD** shows HEAD's lane and the trunk lane: the first lane named `main`, `master`, `trunk`, `develop` or `dev` (for a remote-only lane, after its remote: `origin/main`) that is not HEAD's. A local `feature/main` is not the trunk.
- **Star sizes** (lines changed) load in the background for the newest 400 commits. Until then, stars have a neutral size.

### Connected

| Area | What works on real repositories |
|---|---|
| Opening | Folder picker (Ctrl+O), recent and favourite repositories, drag a folder onto the window, paths on the command line, one tab per repository (opening it again switches to its tab), closing a tab closes the session. While a folder opens, the start screen shows "Opening <folder>…" with a progress bar (the status bar when a repository tab is shown); one open runs at a time |
| Live updates | The core's watcher reports changes on disk (directories git ignores, such as `target/`, are not watched); the active tab loads a change at once (or right after the load or operation running, never dropping it), a file saved in an editor reloads only the working copy (the graph, its lanes and a commit's diff stay as they are), each operation loads its snapshot once, and background tabs refresh when shown. Coming back to the window checks for changes the watcher missed (and every 60 s while it has focus); when watching is degraded (the system's watch limit, too many untracked files) the status bar says so and the check runs every 5 s |
| Graph and panels | Branch lanes, merged work folded into its merge commits (or on named rows), remote-only lanes, tags, `origin` markers, stash markers, ahead/behind, lineage highlighting, search over the loaded commits, Load older. The left panel lists local branches in folders, remotes and their branches, tags and stashes |
| Commit details | Body, files with their line counts, renames and binary flags (the changed-files tree), lines changed, co-authors and a verified signature, loaded when a commit is selected. A merge with folded work (its chip, or Enter on the selected merge) lists the folded commits; each opens with its details and diff while the graph keeps its merge selected. A jump to a folded commit (search, a parent link, Undo, the keyboard) lands on its merge with that commit highlighted in the list, and the commit search finds folded commits through their merge |
| Diffs | Unstaged (working copy vs index), staged (index vs HEAD), per commit (vs first parent). Untracked text files show as all-added |
| Staging | Stage or unstage files, all files, hunks and selected lines; discard files and hunks (with confirmation) |
| Commit | Summary and description, amend, skip hooks, commit & push. Hook failures show git's message |
| Undo / Redo | The core's undo journal; the toolbar shows its entries |
| Remotes | Fetch (all remotes, prune), pull (fast-forward if possible, fast-forward only, rebase; autostash), push, push to a new upstream on a chosen remote, force push with lease. A rejected push offers Pull or Force push |
| Credentials | git's user-name, password, passphrase and host-key prompts open a dialog. The answer goes back to git, and can be remembered for the session |
| Branches | Checkout (double-click a lane or a branch; a remote-only branch creates its tracking branch). With local changes, stash them or bring them along (autostash). Detached checkout of a commit, create a branch at any commit, delete a branch |
| History | Merge into the checked-out branch, rebase the checked-out branch, cherry-pick, revert, reset (soft, mixed, hard) |
| In progress | A banner for merge, rebase, cherry-pick and revert, with the conflicted-file count, Continue (enabled once no file is conflicted), Skip and Abort |
| Stashes | Stash all (including untracked files), pop, drop |
| Terminal | Opens the platform terminal in the repository folder |

### Not connected yet

These are demo-only in the Rust app as they were in the Electron prototype; the core has them all. When one of these is used on a real repository, the app says so instead of pretending:

- clone;
- interactive rebase;
- dropping or rewording a commit;
- creating tags;
- pull requests and hosting accounts;
- restoring a file from a commit;
- file history;
- worktree and submodule panels;
- the 3-pane merge tool for real conflicts (resolve in an editor, then stage).

## Tests

Every crate's tests run in the workspace `cargo test`, without a display: unit tests of the view model and the layout, the backend over real git in an isolated environment, and GPUI's headless `TestAppContext` view and whole-window tests on the demo and on real repositories. At the wave 6 audit there were 525 of them (172 `ui-model`, 42 `ui-repo`, 41 `ui-theme`, 48 `ui-graph`, 79 `ui-panels`, 43 `ui-diff`, 58 `ui-overlays`, 42 `desktop`; the breakdown is in [rust-port-plan.md, Wave 6 status](../management/rust-port-plan.md#wave-6-status)). The smoke run (`xvfb-run -a cargo run -p gitaverse-desktop -- --smoke-test`) opens the real window and draws one frame; it is a step of the local gate ([ci-cd.md](../infrastructure/ci-cd.md#the-local-linux-gate)). `cargo xtask check-a11y` checks the accessibility trees of the built app ([accessibility.md](accessibility.md)). Coverage gates: 90% lines for `ui-model` and `ui-repo`, 70% for the GPUI crates.

## Package

[ADR-0006](../management/decisions/0006-gpui-spike.md) decision 3: cargo-packager 0.11, run as a tool (not a dependency) with the metadata in `crates/gitaverse-desktop/Cargo.toml`:

```sh
cargo install cargo-packager --version ^0.11 --locked
cargo packager --release -p gitaverse-desktop          # → target/packages
```

Each platform builds its own formats: deb, AppImage and pacman on Linux, NSIS and WiX (MSI) on Windows, `.app` and dmg on macOS. rpm comes from `cargo-generate-rpm` and Flatpak from its own manifest. The Linux packages, the release profile (thin LTO, strip) and the app icons are set up and described in [packaging.md](packaging.md). On macOS, `make install` builds the app bundle itself, signed ad hoc ([installing.md](installing.md)). Not set up yet: package signing, the Windows packages, a notarised macOS dmg (cargo-packager's `app` and `dmg` formats are untested) and the updater (decision 4).

## Next steps

1. **Connect the rest.** Clone and init, interactive rebase, reword and drop, tags, the merge tool for real conflicts, restore and file history, worktrees and submodules, hosting accounts and pull requests. All of these exist in the core already.
2. **Release packaging.** Package signing (a project OpenPGP key), a Flathub manifest built from source, and the updater of ADR-0006 decision 4 (`gitaverse-updater`). The Linux packages, the release profile and the icons are done ([packaging.md](packaging.md)).
3. **Accessibility gate.** The Orca pass of the screen-reader checklist ([accessibility.md](accessibility.md#the-screen-reader-pass)) by a person before any release; NVDA, Narrator and VoiceOver come with Windows and macOS.
4. **Memory budget.** Met with the release profile: 239 MB PSS with the 100,000-commit repository open on a quiet machine (budget 250 MB) (`cargo xtask measure-memory`). The GL-enumeration fix of ADR-0006 decision 6 goes upstream to GPUI.
5. **Windows.** Not built or tested at the moment; the code stays. The removed CI jobs, Windows included, went green once ([ci-cd.md](../infrastructure/ci-cd.md#when-ci-comes-back)). macOS builds and passes the gate since 2026-11-05, and `make install` installs the app there ([installing.md](installing.md)); a notarised dmg is still to come.

## History: the Electron prototype

Until 2026-10-27 the desktop app was an Electron window with a React renderer in `apps/desktop`, running the TypeScript core in Electron's main process (`npm run desktop:dev` for the renderer in a browser, `npm run desktop:start` for the window). It was the first implementation of the "Gitaverse v2" design and the reference the Rust app was ported against: the Rust app reached feature parity with it on the demo and on real repositories, and every row of the eight crates' `PARITY.md` files, which map its test files, is Ported. The prototype was then deleted together with the TypeScript core; its source is in the git history (for example `git show b9c399a:apps/desktop/src/App.tsx`).

### How the Rust app differs from the Electron prototype

Feature by feature the Rust app does what the tables above say, on the demo and on real repositories; the features listed under [Not connected yet](#not-connected-yet) are demo-only in both. The differences:

- **No Electron, no IPC.** The core runs in the same process, on GPUI's background executor, and the window calls it through the typed API client; there is no preload, sandbox or CSP. The core starts with the app instead of on the first request, and quitting waits at most 5 s for it to shut down. Closing the last window quits on every platform, macOS included.
- **Cancellation.** Superseded diff, details and churn loads are cancelled, and closing a tab cancels its work (TS let them finish and dropped the result).
- **Graph.** Painted by one custom GPUI element that draws only what is on screen (TS rendered every commit as DOM), so long histories stay smooth. Lane nebulae are not drawn, which matches what the prototype actually showed (its SVG filter region was empty). A star's glow is a soft disc where CSS drew a faint ring.
- **Accessibility.** AccessKit instead of ARIA: interactive elements have roles and names, and static text (commit details, the status bar, section headings, dialog bodies) is exposed through the theme's text helpers. The graph is a list with one item per visible commit; commits outside the viewport have no node.
- **Keyboard.** Keys reach the window wherever focus is, as in TS. Ctrl+Alt+F focuses the left panel's filter. Home/End, Ctrl+Home/End and Ctrl+G (Go to branch) are additions, see "Moving around the graph"; J/K skip the lanes the graph hides. While a dialog, a menu or the command palette is open, Tab and Shift+Tab move only between its own controls and wrap around at its ends; they never reach the title bar or the panels behind it. While the start or loading screen is shown, nothing behind it takes focus, so Tab goes straight from the title bar into the screen.
- **Drops.** Folders can be dropped anywhere, including on the start screen and over dialogs.
- **Icons and fonts.** The about 70 Material Symbols glyphs the app uses are embedded as SVGs (no 5.4 MB icon font); Geist and Geist Mono are embedded in the binary.
- **Dates.** Real repositories use the local time zone from `TZ` or `/etc/localtime`; Windows shows UTC until a Windows time-zone source is added.

Each crate's `PARITY.md` lists its deviations in full.

### Stack

| Concern | Choice |
|---|---|
| Shell | Electron (hardened window: `contextIsolation`, `sandbox`, no Node in the renderer, external links open in the browser, navigation blocked). The main process runs the headless core (`createCore()`), bundled by esbuild from the workspace sources |
| Bridge | `shared/bridge.ts` is the typed contract. The sandboxed preload exposes it as `window.gitaverse` over IPC; the main process accepts calls only from its own window and from a fixed list of methods. The core's own schemas validate every parameter again |
| Renderer | React 19 and TypeScript (strict, same compiler flags as the core), bundled by Vite 6 |
| State | One `AppStore` read through `useSyncExternalStore`; no state library |
| Styling | Plain CSS: theme tokens in `styles/tokens.css` (dark, light, high contrast) and component classes in `styles/app.css` |
| Fonts and icons | Geist, Geist Mono and Material Symbols Rounded, bundled from npm (no network at runtime) |
| Security | A strict CSP is injected into production builds only, because dev mode needs Vite's inline React-refresh script |
| Tests | Vitest with jsdom and Testing Library; a manual clock makes simulated operations deterministic |
| Lint | Its own flat config: typescript-eslint strict type-checked plus React Hooks (React Compiler rules). The root config ignores `apps/**`, because the core's Node-only rules (no timers, no DOM) do not apply to a renderer |

### Layout of the code

```
apps/desktop/
  shared/bridge.ts          renderer ↔ main contract: RepoSnapshot, RepoOp, GitBridge, channels
  electron/
    main.ts                 window, core lifecycle, IPC handlers, folder picker, terminal, events
    preload.ts              window.gitaverse (contextBridge), dropped-file paths (webUtils)
    build.mjs               esbuild bundle of main (ESM) and preload (CommonJS)
    repo/layout.ts          pure: core DTOs → "Universe" snapshot (branch lanes, merged rows, files)
    repo/service.ts         RepoService: open, snapshot, details, churn, diffs, operations
  src/
    main.tsx                entry: fonts, styles, <StoreProvider><App/>
    App.tsx                 window grid, theme, global keyboard, overlays
    data/demo.ts            demo repository from the prototype (commits, lanes, diffs, PR #42, merge conflict)
    model/                  pure logic, fully unit-tested
      graph.ts              geometry, star size and class, visible lanes, lineage, edge paths, month ticks
      fuzzy.ts              command-palette matcher
      rebase.ts             interactive-rebase plan (squash/fixup/drop), replaying a lane
      diff.ts               word-level highlights, split-view rows
      merge.ts              3-pane merge output and conflict markers
    state/
      store.ts              AppStore: per-tab state, every user action (demo simulation or the core via the bridge)
      bridge.ts             window.gitaverse when running in Electron
      keyboard.ts           global shortcuts (palette, H/J/K/L, S/U, Ctrl+Enter, interactive-rebase keys)
      clock.ts              injectable time and timers
    components/             TitleBar, Toolbar, RebaseBanner, StatusBar,
                            graph/Universe, diff/DiffView, diff/MergeTool,
                            panels/LeftPanel, panels/RightPanel,
                            overlays/(CommandPalette, Menus, Screens, Toasts), modals/Modals
```

### How the Electron prototype differed from the prototype file

These were deliberate, and the Rust app keeps their intent (accessible roles and names, bundled fonts and icons, contrast, scrolling, shortcuts):

- **Accessibility.** Clickable elements are real `<button>`s, or have a role and keyboard handling. Tabs, menus, dialogs, the tree, toasts (live region) and the palette (combobox and listbox) have ARIA roles and labels.
- **Offline.** Fonts and icons are bundled instead of loaded from Google Fonts.
- **Contrast.** The Reset button keeps the theme's ink colour, where the prototype forced white text. Forced white was unreadable on the yellow accent of the high-contrast theme.
- **Scrolling.** When a selection or a rebase moves the view, it also scrolls the target lane into view vertically. The prototype only scrolled horizontally.
- **Shortcuts.** Ctrl+T and Ctrl+1–9 work, as the shortcut sheet promises.
- **React keys.** Month ticks get unique keys, because rebased commits keep their dates and a month can appear twice.

### Tests

There are 204 tests in `apps/desktop`, which ran in the root `npm test` and `npm run test:int`; the `PARITY.md` files of the eight UI crates map them to their Rust tests.

- **`desktop` (183, jsdom):**
  - the model (33);
  - the demo store (58), covering every action, its undo, and the simulated operations driven by a manual clock;
  - keyboard handling (15);
  - the store with real repositories through a fake bridge (39);
  - 29 whole-window tests on the demo and 9 on real repositories through the fake bridge.
- **`desktop-main` (14, node):** the snapshot layout (lanes, trunk ownership, stable colours, merged rows, pills, stash commits, detached and unborn HEAD, caps).
- **`desktop:int` (7, node):** `RepoService` against the real core and real git in an isolated environment:
  - open a repository;
  - refuse a non-repository;
  - stage and commit;
  - undo and redo;
  - commit details, line counts and diffs (including untracked files);
  - branches, stash and pop;
  - errors;
  - a conflicting merge, then abort.

The built app was also driven on real repositories through Chromium's DevTools protocol: stage, commit, push to a remote, undo, stash, and checkout with conflicting local changes. The results were checked with plain git.
