# Third-party licences

What Gitaverse's packages and its macOS app contain that others made, under which licences, and where the licence texts are installed. The packages themselves are described in [packaging.md](packaging.md). Last updated: 2026-12-09.

This page is an inventory, not legal advice. Gitaverse's own code is licensed under MIT OR Apache-2.0 ([README](../../README.md#licence)); the logo and the app icons are under CC BY-ND 4.0 ([below](#the-logo-and-app-icons)).

## Where the texts are

Every package installs the folder `crates/gitaverse-desktop/packaging/licences/`, and so does `make install` ([installing.md](installing.md)):

| Package or install | Folder |
|---|---|
| deb, AppImage | `usr/share/doc/gitaverse/` |
| pacman, rpm | `usr/share/licenses/gitaverse/` |
| Flatpak | `/app/share/licenses/gitaverse/` |
| `make install` on Linux | `$(DATADIR)/doc/gitaverse/` (`~/.local/share/doc/gitaverse/` by default) |
| The macOS app (`make install`, `make app`) | `Gitaverse.app/Contents/Resources/licences/` |

| File | Contents |
|---|---|
| `copyright` | The summary: who owns what in the package, and which file holds each licence |
| `LICENSE-MIT`, `LICENSE-APACHE` | Gitaverse's own licence, MIT OR Apache-2.0: copies of the files at the root of the repository, made by `cargo xtask notices` (below) |
| `THIRD-PARTY-LICENSES.txt` | Every Rust crate compiled into the `gitaverse` and `gitaverse-core` programs for Linux (x86_64, aarch64), macOS (x86_64, aarch64) and Windows (x86_64), grouped by licence text, with the full licence texts and the copyright notices the crates ship, and where the source code of each MPL-2.0 crate is published (generated, below) |
| `LICENSE-LUCIDE` | Lucide's ISC licence and the MIT licence of the Feather icons Lucide derives from |
| `LICENSE-MATERIAL-SYMBOLS` | The Apache License 2.0 of Google's Material Symbols |
| `LICENSE-GEIST-OFL.txt` | The SIL Open Font License 1.1 of Geist and Geist Mono |

## What is inside the binaries

`gitaverse`, the desktop app, contains everything in this table. `gitaverse-core`, the command line, contains only Rust crates: those of the headless core, which the app has too, and clap.

| Component | Licence | Copyright notice | Notes |
|---|---|---|---|
| GPUI (`gpui-pre` 0.3.9 and its 14 `gpui-pre-*` crates) | Apache-2.0 | Zed Industries and contributors (the crates' `LICENSE-APACHE` carries no separate notice) | The community publication of Zed's `gpui` crates. Zed the editor is GPL-3.0 and its collaboration server AGPL-3.0, but none of those crates is in Gitaverse's dependency graph; only the Apache-2.0 GPUI crates are |
| Zed forks `zed-font-kit` 0.14.1-zed and `zed-xim` 0.4.0-zed | MIT OR Apache-2.0 (used under Apache-2.0); MIT | Their authors | Pulled in by GPUI; `zed-xim` on Linux only |
| GPUI Kit (`gpui-component` 0.8.0, `gpui-component-macros`, `gpui-base`) | Apache-2.0 | Longbridge | |
| `gpui-kit-assets` 0.8.0 | Apache-2.0 for the crate; **ISC for the icons** | Lucide: "Copyright (c) 2026 Lucide Icons and Contributors"; the icons Lucide derives from Feather: "Copyright (c) 2013-present Cole Bemis" (MIT) | The crate embeds Lucide's SVG icons (the Kit's check marks and clear buttons). The crate's `LICENSE-LUCIDE` is installed unchanged; cargo-about lists the crate only under Apache-2.0, so this file is shipped on its own |
| Geist and Geist Mono (embedded by `gitaverse-ui-theme`) | OFL-1.1 | Copyright 2024 The Geist Project Authors | Fonts embedded in the binary, not installed as font files |
| Material Symbols Rounded (about 70 glyphs embedded as SVG paths by `gitaverse-ui-theme`) | Apache-2.0 | Copyright Google LLC | The 15 icons next to them (30 files) that the font has no glyph for were drawn by Gitaverse's own `draw_tools.py` and are under Gitaverse's licence; the folder's `LICENSE` lists them |
| wgpu, naga and the other rendering crates | MIT OR Apache-2.0 (used under Apache-2.0) | Their authors | |
| `ring` 0.17.14 (TLS cryptography, through `rustls`) | Apache-2.0 AND ISC (parts derived from BoringSSL are ISC) | Their authors | Both texts are in `THIRD-PARTY-LICENSES.txt` |
| `option-ext` 0.2.0 (through `dirs`, which `zed-font-kit` uses) | MPL-2.0 | Its author | File-level copyleft. Used unmodified from crates.io; `THIRD-PARTY-LICENSES.txt` says where its source code is published, as MPL-2.0 section 3.2 asks |
| `dwrote` 0.11.5 (through `zed-font-kit`, Windows only) | MPL-2.0 | Its authors | As `option-ext` |
| ICU4X crates and `unicode-ident` | Unicode-3.0 | Unicode, Inc. | |

The full list is in `THIRD-PARTY-LICENSES.txt`. From `Cargo.lock` on 2026-12-10 it holds 652 crates for the five targets, 695 entries in all, because a crate under two licences (`ring`'s Apache-2.0 and ISC, for example) is counted under each:

| Licence | Crates |
|---|---|
| Apache-2.0 | 475 |
| MIT | 154 |
| ISC | 26 |
| Unicode-3.0 | 20 |
| BSD-3-Clause | 9 |
| CC0-1.0 | 3 |
| Zlib | 3 |
| 0BSD | 2 |
| MPL-2.0 | 2 |
| BSD-2-Clause | 1 |

Where a crate offers a choice ("MIT OR Apache-2.0"), the list names the licence Gitaverse uses it under (Apache-2.0 first). There is no GPL, LGPL or AGPL crate in the binaries: cargo-about accepts only the licences listed in `packaging/about/about.toml` and fails on any other, and cargo-deny checks the same list over the whole dependency graph ([below](#checking-the-dependencies)).

## Not inside the binary

- **git.** Gitaverse runs the system's `git` as a separate program (ADR-0004 decision 3). The deb, rpm, pacman and AppImage packages do not contain it: the first three depend on the distribution's package, the AppImage expects it on the host. **The Flatpak is the exception**: it builds git 2.56.0 from the kernel.org release into the app (GPL-2.0). Flathub publishes the sources of every module it builds, which covers the GPL's source requirement for builds published there; a Flatpak bundle distributed elsewhere must ship or offer git's source with it.
- **System libraries** (libxkbcommon, libxcb, Vulkan, Wayland, fontconfig, freetype, glibc) come from the distribution or the Flatpak runtime under their own licences. **The AppImage is the exception**: linuxdeploy copies libxkbcommon and libxkbcommon-x11 (MIT), libxcb-xkb, libXau and libXdmcp (MIT/X11), libbsd (BSD-style, several notices) and libmd (BSD-style and public domain) into it. Their licence texts are not in the AppImage yet; adding them (from the build machine's `/usr/share/doc/<package>/copyright`) is an open item before an AppImage is published.

## The logo and app icons

The Gitaverse logo (`crates/gitaverse-desktop/packaging/brand/gitaverse-logo.png`) and every icon made from it are © Jose Garcia, licensed under [CC BY-ND 4.0](https://creativecommons.org/licenses/by-nd/4.0/): they may be redistributed unmodified with the software, but not changed. The code's licence does not cover them, and the packages' `copyright` file says so. [TRADEMARKS.md](../../TRADEMARKS.md) says how the name and the logo may be used, and [brand-brief.md §11](brand-brief.md#11-delivered-logo) records the delivery.

## Regenerating the notices

`cargo xtask notices` regenerates `THIRD-PARTY-LICENSES.txt` with [cargo-about](https://github.com/EmbarkStudios/cargo-about) 0.9.3, and copies `LICENSE-MIT` and `LICENSE-APACHE` from the root of the repository into the licences folder. Run it from the repository root whenever `Cargo.lock` or Gitaverse's licence files change, and before every release:

```sh
cargo install --locked cargo-about --version 0.9.3 --features cli
cargo xtask notices           # writes the files that changed
cargo xtask notices --check   # changes nothing; exits 1 if a file is out of date (for CI)
```

The task runs cargo-about once for each program, `gitaverse` (`crates/gitaverse-desktop`) and `gitaverse-core` (`crates/gitaverse-cli`), and merges the two lists into one file, laid out as cargo-about's own text output. The configuration, `crates/gitaverse-desktop/packaging/about/about.toml`, lists the five targets of a release (a crate that only one of them builds is listed for all), leaves out build and dev dependencies (they are not shipped) and the workspace's own crates, and fails if a crate's licence is not on the accepted list. Adding a licence to that list is a decision to record in this page, and to make in `deny.toml` too. cargo-about runs offline after `cargo fetch`, so for a given `Cargo.lock` the output is always the same. A run took about 20 seconds on a 10-core Apple silicon Mac.

For each crate under the Mozilla Public License 2.0, the file also says where its source code is published, as section 3.2 of that licence asks.

The texts that cargo-about cannot see (Lucide's icons inside `gpui-kit-assets`, the fonts and the Material Symbols glyphs) are the separate files above; update them when those assets change.

## Checking the dependencies

`deny.toml` at the root of the repository configures [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), which checks the whole dependency graph: every feature, the five targets, and the build and dev dependencies too.

```sh
cargo install --locked cargo-deny --version 0.22.3
cargo deny check
```

| Check | What fails it |
|---|---|
| `licenses` | A crate whose licence is not on the list, the same as cargo-about's |
| `advisories` | A crate version with a [RustSec](https://rustsec.org) advisory: a vulnerability, an unmaintained or unsound crate, or a yanked version |
| `sources` | A crate from anywhere but crates.io, including git dependencies |
| `bans` | Nothing yet: several versions of one crate are allowed, because GPUI brings some |

A failing advisory is fixed by updating the crate (`cargo update -p <crate>`, then `cargo xtask notices`), or, while no fixed version exists, by an `ignore` entry in `deny.toml` with its reason.
