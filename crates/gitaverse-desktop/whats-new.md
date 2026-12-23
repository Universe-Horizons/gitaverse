# What's new in Gitaverse

<!--
Release notes for people who use Gitaverse. The "What's new" dialog shows them after an update.

- Every change a user can see or feel gets an entry here, as well as its line in CHANGELOG.md.
- Newest first: add entries at the top of the newest "## " section; start a new section, named
  by month, when the month changes.
- Each entry: "### New: Title", "### Improved: Title" or "### Fixed: Title" (title up to 60
  characters), then a comment line with its settings, then one or two plain sentences (up to
  300 characters) on what you can now do and how: where to click, which key.
- Settings: "id: some-words" (required, unique, lowercase letters, digits and hyphens, never
  changed once published), "show: ..." (optional button that opens the feature: shortcuts, profile,
  imagination, init-git, analysis-settings; only where the button opens what the entry is
  about), "icon: ..." (optional icon name), "rev: 2" (optional; raise it only when the entry
  should show again as "Updated"), "platform: macos" (optional; the entry shows only on that
  system: linux, macos or windows).
- Write for people, not developers: no crate, type, file or command names, no backticks.
  **Bold** is for buttons, menus and keys. Write keys as on Linux and Windows (**Ctrl+P**);
  a Mac shows them as Command keys.
-->

## December 2026

### New: Work on two branches at once with worktrees
<!-- id: worktrees; icon: worktree -->
To keep two branches open, each in its own folder and its own tab, press **+** next to **Worktrees** at the top of the left panel. Right-click a worktree there to open it in a terminal, lock it or remove it; before its folder goes, Gitaverse says exactly what you would lose.

### Improved: A branch that is open in another folder
<!-- id: branch-in-worktree; icon: worktree -->
A branch that another worktree has open now carries the worktree icon, on its name beside the history and in the left panel. When you check it out or delete it, Gitaverse says which folder has it, and **Open it** takes you there.

### New: Hide and resize the panels
<!-- id: panels-hide-resize; icon: panel_left -->
Give the graph more room: hide the left panel (**Ctrl+J**), the bottom pane (**Ctrl+L**) or the right panel (**Ctrl+K**) with the button in its corner, and show it again from the toolbar. Drag the line beside a panel to resize it; a double-click puts the automatic size back.

### Improved: The history runs from top to bottom
<!-- id: vertical-history; show: shortcuts; icon: account_tree -->
Every commit now has a row with its time, author and summary, the newest on top, beside the lines of the branches. Double-click a branch's name to check it out, or drag it onto another to merge; **J** and **K** go to the next older and newer commit, **H** and **L** to the branch beside it.

### Improved: Branches side by side have different colours
<!-- id: neighbour-branch-colours; icon: account_tree -->
Two branches next to each other in the history no longer share a colour, so a few of yours may look different. Rest the pointer on a branch's name to dim the other branches.

### New: The key flows of a repository, with Claude
<!-- id: architecture-flows; show: analysis-settings; icon: auto_awesome -->
On the Flows tab of Architecture, press **Find flows with Claude** to see how sign-in, payments and webhooks work, as sequence diagrams. You see the files, the lines and the exact prompt first, every time, and choose what goes; nothing is sent before you press **Send**.

### Improved: Architecture reads more kinds of projects
<!-- id: architecture-more-ecosystems; icon: account_tree -->
Architecture now understands Python, Go, Java, Kotlin and .NET projects, Kubernetes, Helm, Terraform, Pulumi and CloudFormation, GitLab pipelines and more database models. Nothing in examples folders is drawn: not their code, their deployment files or their sample apps.

### New: Correct what the architecture shows
<!-- id: architecture-curation; icon: edit -->
Select a part and open its menu to rename it, add a note or hide it when it is not part of your architecture. Hidden parts are listed in the outline, where you can show them again, and **Save** keeps your changes with the repository.

### Improved: A larger, calmer architecture view
<!-- id: architecture-view-decisions; icon: account_tree -->
The diagram now opens larger, with the outline one key away: **Ctrl+J**. Big diagrams stay readable, with quieter links and names that never get too small, and a removed part says which commit removed it.

### New: See what changed in the architecture
<!-- id: architecture-changes; icon: history -->
In the Architecture view, press **Since** to compare with the saved model, a commit, a tag or a few days ago. New, changed and removed parts say so with a badge, and parts added in the last 90 days glow and show their age.

### Improved: Services at a glance in a folder
<!-- id: folder-services-line; icon: folder_open -->
In a folder without git, each repository in the list now shows its services, data stores and outside systems on a second line, and says when the saved architecture is out of date. Open a row's menu and choose **Architecture** to see it.

### Improved: Animations follow your reduced-motion setting
<!-- id: reduced-motion; icon: tune -->
When your system asks for reduced motion, Gitaverse now shows the end of its animations at once: the glow around a commit, tooltips, progress bars, the page turn in Imagination and everything that moves in Architecture. Change it in your system's accessibility settings.

### New: See the architecture of a repository
<!-- id: architecture-view; icon: account_tree -->
Press **Architecture** in the toolbar, or **Ctrl+Shift+A**, to see what a repository or folder is made of: services, data stores and outside systems, coloured by kind, each with the file that proves it. Point at a part to light up what it talks to.

### New: Architecture diagrams for your README
<!-- id: architecture-export; icon: account_tree -->
Press **Export** in the Architecture view to write six colour diagrams of your system into your README or a document of its own. Exporting again changes only the part Gitaverse wrote, and nothing is written until you press it.

### New: Repositories inside a folder
<!-- id: folder-repositories; icon: folder_open -->
A folder without git now lists the repositories inside it, with their branch, changes and last commit. Click one to open it, or tick several and press **Open selected**.

### Fixed: The clone dialog starts with an empty address
<!-- id: clone-empty-address -->
The address field of the clone dialog no longer comes filled in with a sample repository that you had to clear first. Paste the address of the repository you want; the grey example in the field shows the form it takes.

### Improved: The pencil darkens as you go over a line again
<!-- id: imagination-pencil-builds-up; show: imagination; icon: brush_pencil -->
Going back over a pencil line without lifting the pen now darkens it with every pass, like graphite on paper, as much as separate strokes would; crossings and scribbles darken too, and a turn shows no dark dot. Pencil strokes you drew before look as they did.

### Improved: Thin lines stay whole in thumbnails and zoomed out
<!-- id: imagination-even-thin-lines; show: imagination; icon: brush_pencil -->
Thin pencil and ink lines no longer break into dots or vanish in the gallery's thumbnails, or when you zoom out to see a whole page: each pixel now shows the average of the part of the page it covers, so a line thinner than a pixel looks lighter instead of broken.

### New: Choose how long a stroke's tapered ends are
<!-- id: imagination-taper-length; show: imagination; icon: brush_ink -->
With **Tapered ends** on, a new slider **Taper length** in Imagination's side panel sets how far each end narrows to its point, from 1 to 8 brush sizes. Each brush keeps its own, and strokes you already drew keep theirs.

### Improved: Clean ends where the pen lands and lifts
<!-- id: imagination-clean-tips; show: imagination; icon: brush_ink -->
When your pen lands or lifts, its tip often skids a pixel or two backwards and leaves a small knob or spur on a pointed end: Imagination now cuts that skid off, so lines start and end cleanly (a skid at the end goes as you lift the pen). **Classic smoothing** keeps every tip as drawn.

### Improved: Steadier slow lines
<!-- id: imagination-steadier-lines; show: imagination; icon: brush_ink -->
Slow lines in Imagination now come out steadier: the hand's tremor and the shiver in the line's width are evened out just behind the pen, while handwriting keeps its size and corners. For a brush's earlier feel, turn on **Classic smoothing** under **Smoothing** in the side panel.

### Fixed: Pen settings fit a small window
<!-- id: pen-popover-small-window; show: imagination; icon: brush_ink -->
In a small window the bottom of **Pen** in Imagination's top bar was cut off. It now stays inside the canvas: its readings scroll, and **Fit to my hand** and **Reset** stay in sight at its foot.

### New: Fit the pen's pressure to your hand
<!-- id: imagination-fit-to-my-hand; show: imagination; icon: brush_ink -->
Write a few words with your pen in Imagination, then open **Pen** in the top bar and press **Fit to my hand**: it sets the pressure curve from how hard you press, so your light and firm strokes look different. **Reset** puts the linear curve back.

### Improved: Your tablet's own pressure reading on a Mac
<!-- id: mac-pen-fine-pressure; show: imagination; icon: brush_ink; platform: macos -->
Imagination now reads your tablet's own pressure reading when the tablet sends one, which can be finer than the 256 steps it read before. After a stroke, **Pen** in the top bar says whether the pressure arrived in fine steps or in 256 steps only.

### Improved: See how finely your pen's pressure arrives
<!-- id: pen-pressure-steps; show: imagination; icon: brush_pencil; platform: linux -->
After a stroke, **Pen** in the top bar now also says whether your pen's pressure arrived in fine steps or in 256 steps only.

## November 2026

### Improved: Strokes as smooth as vector lines
<!-- id: imagination-smooth-strokes; show: imagination; icon: brush_pencil; rev: 2 -->
Every line in Imagination is now a smooth outline that follows your pressure, and tapered ends come to a sharp point. The pencil shows paper texture on its edge, the airbrush sprays an even mist, and older drawings get the cleaner edges and keep their shape.

### Improved: Every brush follows your pen's pressure
<!-- id: imagination-pressure-brushes; show: imagination; icon: brush_marker -->
A light press now draws a thinner pencil, marker or airbrush line, and a fainter pencil or airbrush one. **Pen** in the top bar shows how many pen events reach each stroke and tells you when your tablet sends no pressure.

### Fixed: The line you are drawing no longer disappears
<!-- id: imagination-stroke-kept; icon: brush_ink -->
Saving, a second press of the pen or a side button no longer wipes out the stroke under your pen. Imagination now saves after you lift the pen.

### New: Move between branches from anywhere
<!-- id: go-to-branch; show: shortcuts; icon: fork_right -->
Press **Ctrl+G** to jump to any branch, tag or merged work, or use **J** and **K** to move through the commits, **H** and **L** between branches, and **Home** and **End** for a branch's newest and oldest commit.

### Fixed: Real names for merged branches
<!-- id: branch-bar-names; icon: call_merge -->
The graph no longer says "deleted branch". Merged work is named after its branch or pull request.

### Improved: Choose your SSH private and public keys separately
<!-- id: ssh-key-files; show: profile; icon: key -->
In your profile, pick the private key and the public key (.pub) each with its own **Browse…** button, or choose a key found on your computer from the list. Gitaverse fills in the other half and says if they do not match.

### New: Pick up where you left off
<!-- id: reopen-where-you-left-off; icon: restart_alt -->
When you quit, update or restart, Gitaverse opens again with the same tabs, the same selected commit, your unsent commit message and the same window size and theme.

### New: Open any folder, even without git
<!-- id: folders-without-git; icon: folder_open -->
A folder that is not a git repository now opens in its own tab, with its drawings and a count of its files instead of an error.

### New: Start a repository in a few clicks
<!-- id: initialize-git; show: init-git; icon: add_box -->
In a folder tab, click **Initialize git** to choose the branch name, a .gitignore, a README and a licence. Gitaverse can make the first commit for you.

### New: Set the name and email on your commits
<!-- id: profile-editor; show: profile; icon: person -->
Click your profile in the top-right corner to change the name, email and signing key your commits use. A warning dot tells you when git does not know who you are yet.

### New: Imagination, a sketchbook in every repository
<!-- id: imagination; show: imagination; icon: edit -->
Draw with a pen or the mouse and keep your sketches next to your code. Open it with **Imagination** in the toolbar or **Ctrl+Shift+D**.

### New: See how a drawing changed
<!-- id: imagination-history; icon: history -->
In Imagination, press **H** to see every saved version of a drawing, compare any two of them and bring an older one back.

### New: Fill areas and export pictures
<!-- id: imagination-fill-export; icon: paint_bucket -->
The paint bucket (**G**) fills an area with colour, and **Export PNG** in the top bar saves your drawing as a picture.

### New: Draw with only a pen
<!-- id: pen-navigation; icon: nav_pan -->
Pan, zoom and rotate the page with the hand, zoom and rotate tools (**V**, **Z**, **R**) or the round control in the corner, which also has **Undo** and **Redo** buttons. Your pen's side buttons pan and zoom too.

### New: Make the pen feel right
<!-- id: pen-feel; icon: brush_ink -->
**Pen** in the Imagination top bar sets how hard you need to press and shows whether your tablet sends pressure. Each brush can also smooth your lines.

### New: Pages side by side
<!-- id: page-spread; icon: restore_page -->
The pages before and after the one you draw on show beside it: tap one to turn to it, or tap **+** to add a page. Turn off **Page spread** under **View** to hide them.

### New: Pen pressure on a Mac
<!-- id: mac-pen; icon: brush_pencil; platform: macos -->
On macOS, your tablet's pressure and tilt now reach Imagination, and turning the pen around switches to the eraser.

### New: Ask Claude to explain a change
<!-- id: analyse-with-claude; icon: auto_awesome -->
Select a commit or your changes and click **Analyse with Claude** under the graph to see what the change affects, what it adds and removes, and a guided review. Nothing is sent until you confirm.

### New: Changed files as a tree
<!-- id: changed-files-tree; icon: account_tree -->
A commit's files, and your own changes, show as a folder tree with line counts, a filter and a bar that shows where the changes are.

### New: A summary after every update
<!-- id: whats-new; icon: info -->
After each update Gitaverse shows what is new here, once. Open it again any time from the command palette (**Ctrl+P**) with **What's new**.

### Improved: A tidier commit graph
<!-- id: merged-branches-fold; icon: call_merge -->
Merged branches fold into their merge commit, which shows the branch name: click it to see its commits. Choose **Show merged work** in the command palette to unfold them.

### Improved: An easier graph to read
<!-- id: graph-readability; icon: star -->
Big commits no longer crowd out their neighbours, each commit shows the lines it added and removed, and the tooltip waits a moment and is never cut off.

### Improved: Faster and lighter
<!-- id: faster-lighter; icon: bolt -->
Repositories open in a moment, very long histories load in seconds, and Gitaverse uses about a third less memory. Huge diffs stop early with a **Show full diff** button.

### Improved: Changes show up on their own
<!-- id: live-updates; icon: sync -->
Edits, commits and branch changes made outside Gitaverse appear sooner, and the diff stays on screen while it reloads. The status bar tells you when live updates are limited.

### Improved: More things can be undone
<!-- id: more-undo; icon: undo -->
Fetch, pull, merge, rebase, cherry-pick and saving a file can be undone with **Ctrl+Z**, and your uncommitted work stays as it was.

### Improved: Handwriting looks right
<!-- id: handwriting; icon: brush_marker -->
The pencil follows how hard you press, from a faint grey line to solid black, and writing keeps its size instead of shrinking at every turn.

### Improved: Screen readers hear more
<!-- id: screen-reader-graph; icon: visibility -->
A screen reader now tells you how many commits the graph has and where the selected one sits in the history, and it reads notifications out loud as they appear.

### Fixed: The shortcuts sheet is readable
<!-- id: shortcuts-sheet-columns; show: shortcuts; icon: reorder -->
Long descriptions wrap instead of running into the next column. Press **Ctrl+/** to see every shortcut.

### Fixed: Tab stays inside dialogs
<!-- id: tab-stays-in-dialogs; icon: filter_center_focus -->
Pressing **Tab** in a dialog, a menu or the command palette moves through its controls instead of jumping to the window behind it.

### Fixed: The profile button shows your profile
<!-- id: profile-button; show: profile; icon: person -->
The button in the top-right corner shows your profile's name instead of a sample one, and opens the profile editor.

### Fixed: A proper app icon on the Mac
<!-- id: mac-icon; icon: desktop_windows; platform: macos -->
The Dock icon has a black background instead of letting the desktop show through.

### Fixed: Pen pressure arrives reliably
<!-- id: pen-pressure-reliable; icon: my_location -->
The first touch of a stroke picks up your pen's pressure, and a tablet plugged in after Gitaverse started is found.

### Fixed: Undo after a pull, a fetch or a new branch
<!-- id: undo-fixes; icon: redo -->
Undo now works after a pull that stopped on conflicts, after a fetch with recent git versions and after starting a feature, release or hotfix branch.

### Fixed: Lists that stayed out of date
<!-- id: refresh-fixes; icon: inventory_2 -->
Dropping an older stash updates the stash list right away, and a build writing into an ignored folder no longer keeps Gitaverse busy.

### Fixed: Remotes with a custom SSH port
<!-- id: ssh-port-remotes; icon: cloud -->
Remote addresses that name an SSH port, such as ssh://git@example.com:2222/team/app.git, are accepted.
