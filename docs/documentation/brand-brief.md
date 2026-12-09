# Brand brief: Gitaverse

A brief for designing the Gitaverse logo, app icon and basic brand. It describes the product, the visual world the app already has, and what the deliverables must do.

**Status (2026-10-28):** the logo mark is delivered and is the app icon on Linux; see [section 11](#11-delivered-logo). The rest of the kit (wordmark, lockups, one-colour and theme versions, SVG) is still open.

## 1. The product in one line

**Gitaverse is a free, open-source desktop Git client that shows a repository's history as a universe you can explore.** It has no paywall, no account and no telemetry, on Linux, Windows and macOS.

## 2. What it does

- Draws the commit history as an interactive graph you can pan, zoom and search, and it stays fast on repositories with 100,000+ commits.
- Lets you stage files, hunks and single lines; commit, amend, branch, tag and stash.
- Handles merge, rebase (interactive too), cherry-pick, revert and reset, with a built-in conflict editor.
- Runs fetch, pull, push and clone with SSH and HTTPS sign-in.
- Shows pull requests and issues for GitHub, GitLab, Bitbucket, Azure DevOps and Gitea/Forgejo.
- Undoes almost every action safely.
- Has a command palette, fuzzy search, blame and file history, themes and custom shortcuts.

## 3. Who it is for

- Developers who prefer a visual Git workflow to the command line.
- Teams that can't or won't pay per-seat licences.
- Students learning Git and open-source contributors.

Most users are technical and spend hours a day in the app. They value speed, clarity and honesty over decoration.

## 4. The name

**Gitaverse** = *Git* + *universe*. It is one word with a capital G and no hyphen. In code and paths it is written `gitaverse`.

The name carries the core idea: your repository is a universe and every commit is a star in it. The app's own vocabulary already uses this idea: the graph view is called the **Universe**, and commits are sized like stars (*dwarf*, *giant*, *supergiant*).

## 5. Personality

| Is | Is not |
|---|---|
| Calm, clear, precise | Loud, gamified, "hacker" |
| Curious, a sense of wonder | Childish, cartoonish |
| Free and generous: open source, for everyone | Corporate, enterprise, premium |
| Trustworthy: "your work is safe here" | Edgy or aggressive |
| Crafted, modern | Retro sci-fi, neon cyberpunk |

Tone of voice: plain words, short sentences, friendly but not cute. The app explains what will happen before it happens and always offers undo.

## 6. The visual world the app already has

The logo should feel native to the app.

- **Deep-space dark theme (default).**
  - Near-black blue background `#04050b`.
  - Faint nebula glows in violet, blue and pink.
  - A thin starfield behind the graph.
- **Commits are stars.**
  - Each commit is a glowing point with a soft halo, sized by how much it changed.
  - Merges are smaller nodes where two paths join.
- **Branches are coloured lanes.**
  - Each branch is a straight, coloured path of stars running across the canvas.
  - Branches split off and merge back, like orbits or constellation lines.
- **Three themes:** dark (default), light (soft grey `#f4f5f8`) and high contrast (black with yellow `#ffd400`).

### Current colours

| Role | Dark | Light | High contrast |
|---|---|---|---|
| Background | `#04050b` | `#f4f5f8` | `#000000` |
| Accent (brand violet) | `#8e7cff` | `#5a45e0` | `#ffd400` |
| Focus / soft violet | `#b4a9ff` | | |
| Text | `#e6e8ee` | | |

Branch lane colours (colour-blind-friendly, based on Okabe–Ito):

- `#56B4E9` sky blue, used for main;
- `#2BB589` green, used for develop;
- `#E8743B` orange;
- `#CC79A7` pink;
- `#7FA7FF` periwinkle;
- `#E69F00` amber;
- `#B9A6FF` lavender;
- `#6FD3C1` teal.

The logo may use the accent violet plus one or two lane colours. It doesn't need to use all of them.

### Typography

The app uses **Geist** for UI text and **Geist Mono** for code, hashes and branch names, both under the SIL Open Font License. The wordmark should sit well next to Geist. It can be custom lettering or Geist itself with adjustments.

### Current placeholder

The title bar shows a small rounded square with the letters "ga" and the word "Gitaverse". Both are temporary and should be replaced.

## 7. Ideas worth exploring

These are starting points, not requirements.

1. **Branching constellation.** Three or four stars joined by lines that fork and merge, so the mark reads as both a constellation and a Git graph.
2. **Orbit fork.** An orbit path that splits into two and rejoins around a central star, suggesting a branch and a merge.
3. **G from a graph.** The letter G drawn by one lane path that curves round, with a star where a branch leaves or joins.
4. **A star with a lane.** A single bright star (one commit) with a coloured lane passing through it. This is the simplest option and works at 16 px.
5. **Small galaxy.** A spiral whose arms are branch lanes dotted with commits. Use it only if it stays legible at small sizes.

## 8. Requirements

### Deliverables

- **Logo mark (symbol)** that works on its own.
- **Wordmark** "Gitaverse" and a **lockup** (mark plus wordmark), in horizontal and stacked versions.
- **App icon** for each platform:
  - macOS: rounded-square template, 1024 px master;
  - Windows: `.ico` at 16, 24, 32, 48 and 256 px;
  - Linux: `.png` at 16 to 512 px, plus SVG.
- **Small sizes:**
  - title-bar mark at 20 px;
  - favicon at 16 and 32 px;
  - a one-colour version for system trays and notifications.
- **Versions:**
  - for the dark, light and high-contrast themes;
  - full colour, one colour (white and black) and an outline-free version for embossing and stickers.
- **Social and README:**
  - a GitHub social preview at 1280×640;
  - a README banner;
  - a square avatar for the project organisation.
- **A one-page usage guide:**
  - clear space and minimum size;
  - colours with hex values;
  - fonts;
  - do's and don'ts.

### Constraints

- It must read clearly at **16 px**: few elements, no thin hairlines, no tiny text.
- It must work on very dark and very light backgrounds and pass WCAG AA contrast where text is involved.
- Its meaning must not depend on colour alone, because some users are colour-blind.
- It must be original and free of trademark conflicts:
  - **no octopus, sea monster or tentacles**;
  - **don't reuse or modify the official Git logo** (the orange rotated square with branches) or GitHub's Octocat;
  - no rocket, planet with a ring, or other stock "space app" clichés.
- The SVG source must be clean and vector-only, with no embedded raster images.
- The files must be shareable under an open licence, because the project is open source.

## 9. Words to keep in mind

Universe · constellation · stars · orbit · branching paths · calm · clear · free · open · trustworthy · crafted

## 10. Prompt for a design tool

> Design a logo and brand kit for **Gitaverse**, a free, open-source desktop Git client that shows a repository's history as a universe: commits are glowing stars sized by how much they change, and branches are coloured lanes that split off and merge back like constellation lines. The personality is calm, clear, curious and trustworthy, not loud, gamified or corporate. The app's default theme is deep-space dark (`#04050b`) with a violet accent (`#8e7cff`; `#5a45e0` on light) and colour-blind-friendly lane colours (sky `#56B4E9`, green `#2BB589`, orange `#E8743B`, pink `#CC79A7`); the UI font is Geist. Explore 4–5 directions such as a branching constellation, an orbit that forks and rejoins, a "G" drawn by a branch lane, or a single star with a lane through it. Deliver the mark, the wordmark "Gitaverse" (one word, capital G), horizontal and stacked lockups, an app icon (macOS, Windows, Linux) that reads clearly at 16 px, one-colour and dark/light/high-contrast versions, a 1280×640 social preview and a short usage guide. Avoid octopus or sea-monster imagery, the official Git logo, the Octocat, rockets and ringed planets.

## 11. Delivered logo

Delivered on 2026-10-28 by the project owner.

- **The mark.** Glowing ribbons in blue and violet (the starfield inside them) and in gold wrap around a git-branch glyph of four spheres: two blue, two gold, joined by a forking stem. It follows idea 1 (a branching constellation) and idea 2 (orbits around a branch) of section 7.
- **The source file.** `crates/gitaverse-desktop/packaging/brand/gitaverse-logo.png`: 1254 × 1254 px RGB PNG, light art on a near-black background (about `#02010a`, no transparency). It is the master for every icon and is kept unchanged.
- **Rights.** The logo and the icons made from it are © Jose Garcia, licensed under [CC BY-ND 4.0](https://creativecommons.org/licenses/by-nd/4.0/): they may be redistributed unmodified, with the software or on their own, but not changed. The code's licence (MIT OR Apache-2.0) does not cover them. [TRADEMARKS.md](../../TRADEMARKS.md) says how the name and the logo may be used.
- **Where it is used.**
  - The Linux app icon: the hicolor set from 16 to 512 px and a 1024 px transparent master (`packaging/icons/`, `packaging/brand/gitaverse-icon-1024.png`), installed by every Linux package. How they are made is in [packaging.md](packaging.md#app-icon).
  - The X11 window icon (64 px, embedded in the binary). On Wayland the desktop takes the icon from the installed desktop entry.
  - The macOS app icon: `packaging/brand/gitaverse-icon-macos-1024.png`, the transparent master on a black rounded square, which `make app` turns into the bundle's `Gitaverse.icns` ([packaging.md](packaging.md#app-icon)).
  - Not yet: the title bar still shows the "ga" placeholder of section 6, and there is no Windows `.ico` (Windows is not built yet).

### Against the requirements of section 8

| Requirement | Met by the delivered file |
|---|---|
| Reads at 16 px | Not as is: the full mark turns to noise. The 16 to 32 px icons crop to the centre and put it on a dark round plate ([packaging.md](packaging.md#app-icon)) |
| Works on dark and light backgrounds | Dark: yes, it was drawn on black. Light: the transparent version keeps the glow but the dark inside of the ribbons becomes see-through, so it looks pale on light panels |
| Meaning not by colour alone | Yes: the branch glyph is a shape |
| Clean vector SVG | No: the delivery is a raster PNG. An SVG master (and the one-colour and outline versions, which need it) is still to come |
| Wordmark, lockups, theme and one-colour versions, social preview, usage guide | Not delivered yet |
| Shareable under an open licence | Yes: CC BY-ND 4.0, unmodified copies only (above) |

