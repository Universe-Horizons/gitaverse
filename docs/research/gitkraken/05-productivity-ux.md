# Productivity, UX & customisation

What GitKraken Desktop does for speed, keyboard use, customisation and AI help, as of October 2026 (Desktop 12.6), and what Git-Averse should copy, improve on or skip.

## Summary

- **Keyboard-first core.** GitKraken has a **Command Palette** (`Ctrl/Cmd+P`; it was called the "Fuzzy Finder" before v8.0) and about 50 fixed shortcuts, including vim-style `J/K/H/L` graph navigation and single-key `S`/`U` stage/unstage. **You cannot rebind shortcuts.** People have asked for this on the GitKraken feedback board since 2022 and it is still open. Rebindable keys would be an easy way for Git-Averse to stand out.
- **Built-in editor and terminal.** There is a lightweight in-app code editor with save, "Save and stage", encoding selection and Markdown preview (11.7). There is also an **in-app terminal** with `git` autocomplete, per-worktree tabs (12.6) and a newer xterm.js v6 engine (12.0). On the **free Community tier, both work only for public or local repos.** The separate `gk` CLI is free and adds multi-repo "work items" and an MCP server.
- **Profiles** keep identities, integrations, preferences and tabs separate. You need a **paid plan to have more than one.** This is a cheap, high-value feature for Git-Averse to offer free.
- **Themes.** **Custom themes were disabled in 11.8.0** (late 2025) while the UI is rebuilt. Only the light, dark and high-contrast built-in themes are left, plus OS light/dark sync. Git-Averse can win here by supporting custom themes again with an open JSONC/CSS-variable format.
- **AI is GitKraken's main paid push.** It covers commit messages, explaining commits, branches and working changes, stash messages, PR title and description, AI conflict resolution (preview), and the AI Commit Composer (preview) that splits or recomposes commits. GitKraken's hosted default model is Gemini. You can bring your own key for OpenAI, Anthropic, Gemini or Azure, or set a custom OpenAI-compatible URL (Ollama, LM Studio). Usage is metered in **AI credits** (Pro 1M, Advanced 2M, Business 3M, Enterprise 4M per week, resetting Sundays UTC). **Even with your own key, GitKraken still uses up credits.** Git-Averse can offer AI that is purely BYOK or local, with no metering.
- **Recent direction (12.x).** Agent Sessions View for coding-agent CLIs, sign-in moved to the browser, zoom up to 300%, worktree tab grouping, and a credit-usage gauge.

## Features

| Feature | Description | GitKraken tier | Suggested priority (P0–P3) | Notes |
|---|---|---|---|---|
| Command Palette | Fuzzy, context-aware list of commands, files, branches, repos and settings (`Ctrl/Cmd+P`) | Free | P0 | Some commands take a parameter (e.g. "Checkout <branch>"); IDE entries are detected (12.0) |
| Keyboard shortcuts (fixed set) | Shortcuts for staging, committing, navigation, panels and tabs; `Ctrl/Cmd+/` shows the list | Free | P0 | Vim-style J/K/H/L navigation; single-key S/U to stage or unstage |
| Customisable keybindings | Rebind any shortcut | Not available (open request since 2022) | P1 | Something Git-Averse can do better |
| Undo / Redo | Undo the last supported git action (checkout, commit, discard, delete branch, remove remote, reset, rebase/cherry-pick/AI compose) | Free | P1 | Only one level deep; uses reflog/ORIG_HEAD-style tracking |
| Search commits | `Ctrl/Cmd+F` searches commits by message, SHA or author | Free | P0 | Also in the palette as "Search Commits" |
| File history & blame | `Ctrl/Cmd+Shift+H` picks a file, then History/Blame views | Free | P1 | Toggle between diff and blame |
| Tabs & favourites | Several repos in tabs, `Ctrl/Cmd+1-9`, favourite repos `Ctrl+Alt+1-9`, Remember Tabs | Free | P1 | 12.4.1 groups worktree tabs |
| New Tab / Repo Management | Start screen with recent repos, search, clone/init/open | Free | P0 | Revamped in 11.2.1; resizable columns (12.0) |
| Built-in code editor | Edit files in the app; save; Save and stage; encoding; Markdown preview | Free for public/local repos only; Pro+ for private | P2 | Blue dot marks unsaved changes; UTF-8 by default; no encoding conversion |
| Diff/file viewer options | Syntax highlighting toggle, word wrap (11.9), line numbers, font, tab size, EOL | Free | P1 | Editor preferences section |
| In-app terminal | Built-in terminal that opens in the repo or worktree, with git autocomplete, tabs and drag-drop paths | Free for public/local repos only; Pro+ for private | P2 | xterm.js v6 (12.0); tabs per worktree (12.6); dims when not focused |
| Open in external terminal | `Alt/Opt+T` opens the OS terminal; custom command with `%d` | Free | P0 | Cheap to build |
| External editor / diff / merge tools | Choose VS Code, IntelliJ, custom path; external diff/merge (`Ctrl/Cmd+D`) | Free | P1 | Detected IDEs show in the palette |
| GitKraken CLI (`gk`) | Git passthrough, multi-repo work items, AI commit/PR, workspaces, MCP server | Free (AI parts need an account/plan) | P3 | A separate binary; companion tool, not core |
| Profiles (multiple) | Separate identity, integrations, preferences, tabs and avatar per profile; can sync to global .gitconfig | Paid (Pro+) | P1 | Making a profile copies current tabs; switch from the palette |
| Built-in themes | Light, dark, high-contrast; "Join the Light/Dark side" command | Free | P0 | |
| System theme sync | Follow OS light/dark | Free | P1 | |
| Custom themes | JSONC theme files in `~/.gitkraken/themes`, reloaded live | Disabled since 11.8.0 | P2 | Bring this back as a selling point |
| UI customisation | Date/time locale, initials vs avatars, which graph columns to show, hide Launchpad, notification position | Free | P1 | |
| Zoom | Zoom from 140% to 300% (12.1/12.3); status bar and View menu; `Ctrl/Cmd +/-/0` | Free | P1 | Accessibility |
| Fullscreen & panel toggles | F11 / Ctrl+Cmd+F; toggle left panel `Ctrl/Cmd+J`; toggle commit panel `Ctrl/Cmd+K`; Esc closes a panel | Free | P1 | |
| Notifications | Toasts and desktop notifications; position can be set; marketing toggle | Free (turning off marketing needs a paid plan) | P2 | Git-Averse: no marketing at all |
| Onboarding / sign-in | First-run flow, account sign-in through the browser (12.3), auto-connect providers (12.4) | Free (account required) | P2 | Git-Averse: no account needed |
| Auto-fetch / auto-prune | Fetch every 0–60 minutes; prune stale refs | Free | P1 | Belongs to background-productivity features |
| Logs / support | Activity, error and performance logs; extended logging | Free | P3 | |
| AI commit message | Write the summary and body from staged changes; also when amending | Paid (Pro+); Community has a limited allowance | P2 | Sparkle button next to the message box |
| AI explain commit(s) | Summarise one or more selected commits | Paid | P2 | Explain button in the Commit Panel |
| AI explain branch / working changes | Summarise branch since base, or the uncommitted changes (11.6/11.7) | Paid | P3 | |
| AI stash message | Write the stash message | Paid | P3 | |
| AI PR title & description | Write PR text, following PR templates | Paid | P3 | GitHub/GitLab/Bitbucket/Azure DevOps |
| AI Commit Composer | Group WIP or recompose a commit range into logical commits; reorder/squash/reword; undo | Paid, preview | P3 | 12.5: skips lockfiles, keeps authors, adds co-authors |
| AI conflict resolution | Auto-resolve each hunk with an explanation and confidence | Paid, preview | P3 | Covered in more depth in 03-merge-rebase-conflicts |
| AI provider settings / BYOK | OpenAI, Anthropic, Gemini, Azure (Advanced+), custom URL (Ollama, LM Studio, OpenRouter); model per feature | Pro+ (Azure/private providers need Advanced+) | P2 | Custom URL is the only choice on On-Prem |
| AI custom instructions | Prompt additions per feature (global, commit, explain, stash, PR, conflicts, composer) | Paid | P2 | e.g. Conventional Commits, 72-character subject |
| AI credits / usage gauge | Weekly credits per user plus an org pool and add-on purchases; gauge in the profile menu | Paid (Community has 250k/week on GitLens) | Not applicable | Git-Averse should not meter; BYOK/local only |
| Org AI controls | Turn off AI, limit models, set org keys | Business/Enterprise | P3 | |
| Agent Sessions View | Left-panel dashboard of coding-agent sessions per worktree with live status | Free/Paid (not clear) | P3 | 12.0+; Claude Code, Codex, Copilot CLI, Cursor, OpenCode, Gemini CLI |

### Command Palette

- **How to open:** `Cmd+P` / `Ctrl+P`, the wand icon in the top-right toolbar, or Help > Open Command Palette. It works from any panel.
- **How it behaves:** fuzzy filtering as you type and Enter to run. The list changes with context: repo state, which repo is open, which integrations are set up and which IDEs are installed. Some entries ask for a value after you pick them ("Checkout <branch>", "Create File <name>", "Search Commits <msg/sha/author>", "Switch to Profile <name>").
- **Command categories:**
  - **Repo:** Close Tab, Open Repo, Open in file manager / IDE / External Editor / Diff-Merge Tool / terminal, Clone, Init, Open, Perform Repo Maintenance.
  - **Settings:** Git Flow, LFS, GPG, Manage Account, Settings, Switch to Profile, "Join the Light/Dark side".
  - **View:** Zoom in/out/reset, Keyboard Shortcuts, Toggle Left Panel, Toggle Commit Detail, Toggle Syntax Highlighting, Toggle Theme.
  - **History:** Blame, History, Search Commits.
  - **Core:** Undo, Redo.
  - **File:** Create, Delete, Open, View, Edit, Discard all, Stage all, Unstage all.
  - **Stash:** Create, Apply, Pop.
  - **Branch:** Create Branch, Create Tag / Annotated Tag, Rename, Fetch All, Pull, Push, Start PR, View WIP.
  - **Checkout:** Checkout <branch>.
  - **Patch:** Create a patch from WIP, Apply patch.
  - **Logs:** Activity, Error, Performance, Release Notes.
- **History:** it was renamed from "Fuzzy Finder" to "Command Palette" in v8.0.0 (2021). 12.0 added detected-IDE "Open in…" entries.

### Keyboard shortcuts

| Action | macOS | Win/Linux |
|---|---|---|
| Shortcut list | `⌘/` | `Ctrl+/` |
| Create branch / Fetch all | `⌘B` / `⌘L` | `Ctrl+B` / `Ctrl+L` |
| Stage / unstage the current file | `S` / `U` | `S` / `U` |
| Stage all / Unstage all | `⌘⇧S` / `⌘⇧U` | `Ctrl+Shift+S` / `Ctrl+Shift+U` |
| Commit / Stage all and commit | `⌘Enter` / `⌘⇧Enter` | `Ctrl+Enter` / `Ctrl+Shift+Enter` |
| Focus commit message | `⌘⇧M` | `Ctrl+Shift+M` |
| Graph navigation | `J/K/H/L` or arrow keys; `Shift+J/K` move within the branch | same |
| First / last commit | `⌘↑` / `⌘↓` | `Ctrl+Home` / `Ctrl+End` |
| Undo / Redo | `⌘Z` / `⌘Y`, `⌘⇧Z` | `Ctrl+Z` / `Ctrl+Y`, `Ctrl+Shift+Z` |
| Palette / Search commits | `⌘P` / `⌘F` | `Ctrl+P` / `Ctrl+F` |
| Open repo / browse for repo / Repo Mgmt | `⌘⇧O` / `⌘O` / `⌘⌥O` | `Ctrl+Shift+O` / `Ctrl+O` / `Ctrl+Alt+O` |
| File history and blame | `⌘⇧H` | `Ctrl+Shift+H` |
| Left panel filter | `⌘⌥F` | `Ctrl+Alt+F` |
| Terminal / File manager | `⌥T` / `⌥O` | `Alt+T` / `Alt+O` |
| Diff/merge tool | `⌘D` | `Ctrl+D` |
| Fullscreen | `Ctrl⌘F` | `F11` (11.7) |
| Zoom | `⌘=`, `⌘-`, `⌘0` | `Ctrl+=`, `Ctrl+-`, `Ctrl+0` |
| Toggle left panel / commit panel | `⌘J` / `⌘K` | `Ctrl+J` / `Ctrl+K` |
| New tab / close tab / tab N / next/previous tab | `⌘T` / `⌘W` / `⌘1-9` / `⌘Tab`, `⌘⇧Tab` | Ctrl equivalents |
| Favourite repo N | `⌃1-9` | `Ctrl+Alt+1-9` |

There are some edge cases to copy. `Ctrl+F` depends on focus: it searches commits in the graph but searches inside a file when file content has focus. "Select First" picks the WIP or conflict node when there is one (11.6). Esc closes the panel that is open.

### Undo / Redo

GitKraken can undo only the most recent supported action: checkout, commit, discard, delete branch, remove remote, reset, and, since 11.7, interactive rebase, multi-commit cherry-pick, drop/reword and AI recompose. You can redo only what you just undid. It is available from the toolbar button, the palette and the shortcuts.

### Built-in code editor and file viewer

- **How to open:** right-click a file and choose "Edit file", use "Edit this file" or "Edit in working directory" from a diff, or use the palette command "Edit File <name>".
- **Saving:** `Ctrl/Cmd+S`. A blue dot on the tab marks unsaved changes. When you stage, you choose "Save and stage" or "Stage saved changes only".
- **Encoding:** UTF-8 by default. You can change it per file or in the repo's Encoding preference. GitKraken does not convert encodings when it saves.
- **Markdown:** Code/Preview modes (11.7, `.md` only).
- **Display:** word wrap toggle for diff, file, history and conflict views (11.9). Syntax highlighting toggle (`.vue` treated as HTML since 11.6). Search within the file.
- **Preferences:** font, size, tab width, EOL, syntax highlighting, line numbers, word wrap.
- **Community tier:** public and local repos only.

### In-app terminal and GitKraken CLI

- **How to open:** toolbar Terminal button or the palette. It starts in the active repo or worktree directory.
- **Tabs (12.6):** each repo or worktree keeps its own tabs. Long-running commands keep going when you switch. A coding agent started in a worktree opens in a new tab.
- **Input:** `git` command and flag autocomplete (third-party autocomplete tools can break it). Dragging a file or text into the terminal inserts it.
- **Panel:** resizes, minimises to its header, trash icon kills the session, and dims when it loses focus (12.1–12.2).
- **Preferences:** font, size, line height, cursor, autocomplete.
- **Shells:** macOS/Linux use the OS default shell (zsh, bash). Windows supports PowerShell and Bash.
- **Engine (12.0):** xterm.js v6 with WebGL rendering, ligatures and Powerline glyphs.
- **External terminal:** `Alt+T`, with a custom command template using `%d`.
- **`gk` CLI:** a free separate binary.
  - Git passthrough (`gk status`).
  - Work items: `gk work start|commit --ai|push|pr create --ai|end` across several repos.
  - `gk ws list` for workspaces.
  - An MCP server for agents.
  - Older versions had `gk blame/diff/history/graph` inside the Terminal panel.

### Profiles

- **What a profile stores:** General, Integrations and UI preferences, open tabs, integration accounts, the author name and email, and an avatar. The avatar comes from the provider or Gravatar; you cannot upload one.
- **Creating one:** profile icon (top right) > Manage Profiles > add a name, author and email. The new profile **copies the current tabs**.
- **Switching:** the profile menu or the palette ("Switch to Profile X").
- **Git config:** the option "Keep my .gitconfig updated with my profile info" writes `user.name` and `user.email` to the global config.
- **Main use:** separate GitHub accounts, since GitKraken connects only one account per provider per profile.
- **Tier and robustness:** more than one profile needs a paid plan. 12.4.1 fixed a startup hang when a profile file had no name, so a broken profile must not stop the app from starting.

### Themes and UI preferences

- **Built-in themes:** light, dark and high-contrast. Switch them from Preferences > UI Customization or the palette ("switch theme" / "Join the Light side"). OS sync is available.
- **Custom themes (legacy, disabled since 11.8.0):**
  - `.jsonc` files in `~/.gitkraken/themes/`, made by copying `*.jsonc-default`.
  - Each file needs a `meta.name` and a `scheme` of light or dark.
  - Colour values allow the CSS functions `calc`, `hsl(a)`, `rgb(a)`, `min`, `max` and `var`, and the LESS functions `darken`, `lighten`, `fade`, `saturate`, `desaturate` and `mix`.
  - Changes reload live. An invalid file falls back to the default dark theme.
- **UI Customization settings:** theme, notification position, date/time locale and format, initials vs avatars, graph columns (branch, tags, author, message, SHA), hide Launchpad in the status bar, show the Agents view toggle.
- **Zoom:** 140/150/175/200% (12.1), then 250/300% and View menu items (12.3).

### Notifications and onboarding

- **Notifications:** desktop notifications on/off; toast position. The **"Receive Marketing and Help Notifications"** setting can be turned off only on paid plans, which users dislike.
  - 12.3 added a toast when the file watcher stops seeing changes.
  - 12.5 made progress toasts show stage and counts.
- **Onboarding:**
  - **Account:** an account is required. Since 12.3 you sign in through the browser at gitkraken.dev, and since 12.4 signing in with a single profile connects your Git providers automatically.
  - **Getting a repo:** the New Tab screen leads to clone (shallow clone, sparse checkout), init or open.
  - **Plan limits:** Community users hit the "public repos only" wall for private remotes.

### AI features

- **Features:**
  - Commit message: sparkle button with staged changes; also works when amending.
  - Explain: one or more commits (Commit Panel), a branch (right-click), or working changes.
  - Stash message.
  - PR title and description: follows the PR template; works with GitHub, GitLab, Bitbucket and Azure DevOps.
  - Commit Composer (preview): for WIP or a contiguous range on the current branch with no merges inside it.
    - Nothing changes until you click "Create commits". "Reset" goes back to the start inside the composer, and the change can be undone afterwards.
    - 12.5: retries generated groups, skips lockfiles to save tokens, keeps original authors and adds co-authors.
  - Conflict auto-resolve (preview): explanation and confidence for each hunk.
- **Providers:**
  - The default is Gemini hosted by GitKraken.
  - Bring your own key: OpenAI, Anthropic, Gemini, or Azure (Advanced+).
  - Custom URL: OpenAI-compatible endpoints such as Ollama (11.4), LM Studio or OpenRouter. GitKraken does not validate these.
  - You choose a model for each feature (11.5).
  - The model lists get updated regularly; 12.6 lists Claude Sonnet 5 and GPT-5.6.
  - On-Prem installs can use only a custom URL.
- **Custom instructions:** global, plus one each for commit, explain, stash, PR, conflicts and composer.
- **Credits (2026):**
  - Weekly per-user allowance: Community 250k, Pro 1M, Advanced 2M, Business 3M, Enterprise 4M. The allowance resets on Sunday (UTC) and does not roll over.
  - When a user runs out, usage draws from the organisation pool, then from purchased add-ons.
  - BYOK still uses up credits, "for the feature functionality". The older unit was tokens (Pro 250k/week and so on).
  - A gauge in the profile menu shows usage (11.5); the org pool shows in usage details (12.3).
- **Admin controls:** menus hide AI items when AI is disabled or blocked by the organisation (11.8). Organisations can disable AI, restrict models and set keys centrally.
- **Timeline:**
  - 11.0: commit messages and explain.
  - 11.1: PR text, stash, amend, more providers.
  - 11.2: conflict resolution.
  - 11.3: composer.
  - 11.5: model selection and gauge.
  - 11.6: explain working changes, custom endpoints.
  - 11.7: explain branch.
  - 12.0: Agent Sessions View.

## Implementation notes for Git-Averse

- **Command palette:** build one command registry that the menus, the palette and the keybindings all read from. Each command has an id, a title, a category, a `when` context (repo open, has stash, has conflicts) and optional argument providers (lists of branches, files, profiles).
  - Fuzzy matching: use an fzf-style scorer such as `fuzzysort`/`fzf-for-js` or `nucleo` (Rust). Rank recently used commands higher.
  - Data sources: branch and tag lists from `git for-each-ref`, file lists from `git ls-files`.
- **Keybindings:** use VS Code-style `keybindings.json` with `when` clauses. Ship GitKraken-compatible defaults, including `J/K/H/L` and single-key `S`/`U` (only active when the file list has focus), so switching is painless. Add a searchable shortcuts editor that shows conflicts. This fixes a pain point GitKraken has left open for years.
- **Undo:** keep an operation journal with the ref, HEAD and index snapshot taken before each action, and support **more than one level of undo**.
  - **Checkout, commit, reset, rebase:** restore the ref and HEAD from the reflog or `ORIG_HEAD` (`git update-ref`, `git reset --keep`).
  - **Delete branch:** keep the deleted tip SHA so the branch can be recreated.
  - **Discard:** snapshot the file contents first, using `git stash create` or by writing blobs with `git hash-object -w`, so it can be restored.
  - **Remove remote:** store its config so it can be re-added.
- **Editor:** embed Monaco or CodeMirror 6, which give syntax highlighting, word wrap, search and Markdown preview at little cost.
  - **Encoding:** detect it (`chardet`/`encoding_rs`) and honour `.gitattributes` `working-tree-encoding`.
  - **Staging:** "Save and stage" writes the file and then runs `git add`, or `git_index_add_bypath` in libgit2.
  - **Free:** never limit it to public repos.
- **Terminal:** xterm.js v5/v6 (WebGL addon) with `node-pty` (Electron) or `portable-pty` (Tauri/Rust).
  - **Tabs:** one tab set per repo or worktree; kill and minimise controls; dim when the terminal loses focus.
  - **Completion:** git completion through the shell's own completion, or a small built-in spec similar to Fig/`inshellisense`.
  - **External terminal:** a custom command template with `%d`.
- **Profiles:** a profile is a folder containing settings.json, tabs.json and per-provider credential references stored in the OS keychain (`keytar`/`keyring`).
  - **Identity:** apply it per repo with `git config user.name/email`, or offer to write global or `includeIf` config. `includeIf "gitdir:~/work/"` is better than overwriting the global config.
  - **Robustness:** check profile files at startup and fall back safely if one is broken.
  - **Free:** as many profiles as the user wants.
- **Themes:** expose every colour as a CSS custom property. Themes are JSON or JSONC files with `name`, `scheme` and `colors` (the graph lane palette included), stored in `~/.config/git-averse/themes`, live-reloaded and checked against a JSON Schema.
  - **Bad theme files:** show the error and fall back to the base theme.
  - **Ship:** light, dark, high-contrast and OS sync.
  - **Import:** consider importing VS Code theme colours.
- **Zoom and accessibility:** set zoom with Electron `webContents.setZoomFactor` or CSS scaling from 50% to 300%. Respect `prefers-reduced-motion` and `prefers-contrast`.
- **Notifications:** an in-app toast queue plus OS notifications (Electron `Notification` / `tauri-plugin-notification`). **No marketing notifications.** Show a toast when the file watcher fails (as in 12.3).
- **Onboarding:** **no account needed.** The first-run flow should:
  - detect `user.name`/`user.email` from git config, or ask for them;
  - pick a theme;
  - detect installed IDEs and diff tools;
  - open recent repos.
- **AI:** add a provider abstraction (OpenAI-compatible chat API, Anthropic, Gemini, Ollama/LM Studio local) with a model choice per feature and custom instructions per feature. **No hosted service and no credits:** the user's own key or a local model only, which also avoids the privacy questions.
  - **Inputs:**
    - Commit message: `git diff --cached`. Explain: `git show`. Explain branch: `git diff $(git merge-base base HEAD)..HEAD`.
    - Trim lockfiles and generated files to save tokens, as GitKraken does since 12.5.
  - **Composer:**
    - Build each proposed commit by applying hunks to a temporary index (`GIT_INDEX_FILE` + `git apply --cached`).
    - Show a preview and change nothing until the user confirms.
    - Make it undoable.
  - **Admin:** a policy file can turn AI off completely.
- **CLI:** a later `ga` companion CLI could open the GUI at a repo (`ga .`), similar to `gk`. Keep it out of the MVP.

## Sources

- https://help.gitkraken.com/start-here/command-palette
- https://help.gitkraken.com/gitkraken-desktop/keyboard-shortcuts/
- https://help.gitkraken.com/?p=1998
- https://help.gitkraken.com/start-here/tips/
- https://help.gitkraken.com/gitkraken-client/undo-and-redo
- https://help.gitkraken.com/start-here/preferences/
- https://help.gitkraken.com/start-here/profiles
- https://help.gitkraken.com/?p=2027 (themes)
- https://help.gitkraken.com/gitkraken-client/editing-files
- https://help.gitkraken.com/gitkraken-desktop/terminal/
- https://www.gitkraken.com/cli
- https://help.gitkraken.com/gitkraken-desktop/gkd-gitkraken-ai
- https://help.gitkraken.com/gk-dev/gk-dev-ai-credits-faq/
- https://help.gitkraken.com/general/gitkraken-ai-faq/
- https://www.gitkraken.com/pricing
- https://www.schneider.im/lu/gitkraken-new-list-prices-for-new-sales-and-renewals/
- https://help.gitkraken.com/release-notes/current/
- https://help.gitkraken.com/gitkraken-desktop/11x/
- https://www.gitkraken.com/blog/gitkraken-desktop-11-1-ai-that-pulls-its-weight
- https://gitkraken.com/blog/gitkraken-desktop-11-8-visibility-where-it-matters-undo-when-it-doesnt
- https://www.componentsource.com/product/gitkraken/releases/2656671 (v8.0.0: Fuzzy Finder renamed to Command Palette)
- https://www.componentsource.com/zh-hans/product/gitkraken/releases/2959401 (v12.0.0)
- https://feedback.gitkraken.com/suggestions/284988/customize-keyboard-shortcuts
- https://feedback.gitkraken.com/suggestions/258019/comment/771216
