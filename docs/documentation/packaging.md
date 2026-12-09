# Packaging

How the Linux packages of the desktop app (`gitaverse`) are built, what each one contains, how the app icon is made from the logo, and what is not set up yet. The packaging decision is [ADR-0006 decision 3](../management/decisions/0006-gpui-spike.md#decision); the licences the packages carry are in [third-party-licences.md](third-party-licences.md). On macOS, `make install` builds and installs an app bundle instead ([installing.md](installing.md)); cargo-packager's Windows and macOS formats stay configured but are not built or tested. Last updated: 2026-12-09.

## Formats

| Format | Tool | Output | Verified on 2026-10-28 |
|---|---|---|---|
| deb | cargo-packager 0.11 | `target/packages/gitaverse_<version>_amd64.deb` | Built; contents listed |
| AppImage | cargo-packager 0.11 (downloads linuxdeploy and its AppImage plugin into `~/.cache/.cargo-packager/`) | `target/packages/gitaverse_<version>_x86_64.AppImage` | Built; extracted; `--smoke-test` passed under Xvfb |
| pacman | cargo-packager 0.11 | `target/packages/gitaverse_<version>_x86_64.tar.gz` and its `PKGBUILD` | Built; contents listed (not installed: no Arch machine) |
| rpm | cargo-generate-rpm 0.21 | `target/generate-rpm/gitaverse-<version>-1.x86_64.rpm` | Built; contents and requirements listed (not installed: no Fedora machine) |
| Flatpak | flatpak-builder and the manifest `packaging/linux/io.github.Universe_Horizons.Gitaverse.yml` | A local repository and a `--user` install | Built and installed; git inside the sandbox works; `--smoke-test` passed under Xvfb |

Paths in this page are relative to the repository root; `packaging/` means `crates/gitaverse-desktop/packaging/`. The metadata lives in `crates/gitaverse-desktop/Cargo.toml` (`[package.metadata.packager*]` and `[package.metadata.generate-rpm*]`).

## The release build

Every package takes `target/release/gitaverse`, built with the workspace's `[profile.release]` (thin LTO across the workspace and GPUI, symbols stripped):

```sh
cargo build --release -p gitaverse-desktop --bin gitaverse
```

The release notes and the commit are built into the binary for the "What's new" dialog ([desktop-ui.md](desktop-ui.md#whats-new)): the notes are [`crates/gitaverse-desktop/whats-new.md`](../../crates/gitaverse-desktop/whats-new.md), embedded with `include_str!` (always in the crate's package and in source tarballs), and `build.rs` asks git for the commit (only when the source tree is the top of its repository, so a tarball unpacked inside another repository does not take that one's commit). When building from a source tarball without `.git`, set `GITAVERSE_BUILD_COMMIT` to the commit (7 to 64 hex digits); without it the build is told apart by a hash of its release notes.

On the 8-core development machine (shared with other builds) a clean build took 12 min 15 s and peaked at 1.4 GB of memory; a rebuild after changes to workspace crates took 6 min 40 s, most of it the LTO step. The binary is 84 MB stripped and links only libxcb, libxkbcommon(-x11), libgcc_s and glibc; Vulkan, Wayland, fontconfig and freetype are loaded at run time ([rust-coding-standards.md §15.8](rust-coding-standards.md#158-build-environment)). The build machine's glibc sets the oldest glibc the binary runs on (the binary built here needs glibc 2.39); release builds should come from the oldest distribution the project supports.

## Building the packages

Install the tools once:

```sh
cargo install --locked cargo-packager --version ^0.11
cargo install --locked cargo-generate-rpm
```

### deb, AppImage and pacman

```sh
cargo packager --release -p gitaverse-desktop -f deb,appimage,pacman
```

`--release` runs the release build first (`before-packaging-command`). Leaving out `-f` builds every listed format, including the untested Windows and macOS ones, which fail on Linux.

- The deb depends on `git` and on the libraries GPUI loads (`libxkbcommon0`, `libxkbcommon-x11-0`, `libxcb1`, `libvulkan1`, `libwayland-client0`, `libfontconfig1`, `libfreetype6`).
- The AppImage contains the binary and the same files as the deb. linuxdeploy also copies the libraries the binary links that are not part of every base system: libxkbcommon, libxkbcommon-x11, libxcb-xkb, libXau, libXdmcp, libbsd and libmd (into `usr/lib`). It does not bundle git, glibc, libxcb or the libraries loaded at run time (Vulkan, Wayland, fontconfig, freetype): it expects them, and git, on the host.
- The pacman output is a tarball with a `PKGBUILD` next to it, the input of `makepkg` and the AUR. Its dependencies use Arch's names (`git`, `vulkan-icd-loader`, `wayland` and so on).
- **AppImageLauncher.** On a machine where AppImageLauncher is installed, its `binfmt_misc` handler takes over every program with the AppImage magic bytes. cargo-packager clears those bytes in its copy of linuxdeploy but not in linuxdeploy's AppImage plugin, so the AppImage step stops with `subprocess failed (exit code 127)`. `APPIMAGELAUNCHER_DISABLE=1` does not help. The fix is to clear the plugin's magic bytes once, as cargo-packager does for linuxdeploy: `dd if=/dev/zero bs=1 count=3 seek=8 conv=notrunc of=~/.cache/.cargo-packager/AppImage/linuxdeploy-plugin-appimage.AppImage`. The same handler stops `--appimage-extract` on the finished AppImage; run it on a copy with the same three bytes cleared.

### rpm

After the release build:

```sh
cargo generate-rpm -p crates/gitaverse-desktop
```

cargo-generate-rpm finds the shared libraries the binary links and adds them as requirements; git and the libraries loaded at run time are listed by their Fedora names (`git`, `vulkan-loader`, `libwayland-client`, `fontconfig`, `freetype`) in `[package.metadata.generate-rpm.requires]`. The payload is zstd-compressed.

### Flatpak

The manifest uses the `org.freedesktop.Platform` 26.08 runtime and packages the release binary built on the host. The freedesktop runtime has ssh and gpg but no git, so the manifest builds git 2.56.0 from the kernel.org release tarball (checked by SHA-256) without Tcl/Tk, Perl, Python, gettext or the documentation. It needs the runtime and the SDK (about 1 GB to download, 4 GB with the extensions flatpak installs alongside), which install per user, without root:

```sh
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user flathub org.freedesktop.Platform//26.08 org.freedesktop.Sdk//26.08
cargo build --release -p gitaverse-desktop --bin gitaverse
flatpak-builder --user --install --force-clean --state-dir target/flatpak/state \
  target/flatpak/build crates/gitaverse-desktop/packaging/linux/io.github.Universe_Horizons.Gitaverse.yml
flatpak run io.github.Universe_Horizons.Gitaverse
```

The first build took 14 minutes, most of it downloading and compiling git; later builds reuse the cached git module.

**Sandbox permissions.** The least the app needs to work as a Git client, each for a stated reason:

| Permission | Why |
|---|---|
| `--socket=wayland`, `--socket=fallback-x11`, `--share=ipc` | GPUI draws through Wayland, or through X11 where there is no Wayland. `fallback-x11` grants X11 only when Wayland is missing; `ipc` is needed by X11's shared memory |
| `--device=dri` | Vulkan rendering through wgpu |
| `--share=network` | Fetch, pull, push and clone, and the hosting integrations |
| `--filesystem=home` | Repositories are folders the user picks anywhere under the home folder, and git must read and write them in place, with their hooks, `.git` internals and worktrees; git also reads `~/.gitconfig`, `~/.config/git` and `~/.ssh/known_hosts` from there. The document portal hands out single files or a folder through a FUSE path, which breaks git's paths in other worktrees, submodules and the app's recent list, so it is not enough on its own. A repository outside the home folder is granted with `flatpak override --user --filesystem=<path> io.github.Universe_Horizons.Gitaverse` |
| `--socket=ssh-auth` | SSH remotes authenticate through the user's SSH agent, so keys never need to be readable by the sandbox |

Not granted: `--filesystem=host` (the whole system), `--device=all`, the session or system bus beyond the portals, and `--socket=pulseaudio`.

**Flathub.** A Flathub submission builds from source instead of taking a host binary: the crates vendored with `flatpak-cargo-generator`, the Rust SDK extension at the toolchain of `rust-toolchain.toml`, and the public homepage and screenshots the metainfo file still lacks. That is an open item below.

## What each package contains

| Path (deb, AppImage, pacman, rpm) | Flatpak | Contents |
|---|---|---|
| `usr/bin/gitaverse` | `/app/bin/gitaverse` | The binary |
| — | `/app/bin/git`, `/app/libexec/git-core/` | git 2.56.0 (Flatpak only) |
| `usr/share/applications/gitaverse.desktop` | `/app/share/applications/io.github.Universe_Horizons.Gitaverse.desktop` | The desktop entry (`packaging/gitaverse.desktop`) |
| `usr/share/icons/hicolor/<size>/apps/gitaverse.png` | `/app/share/icons/hicolor/<size>/apps/io.github.Universe_Horizons.Gitaverse.png` | The app icon at 16, 24, 32, 48, 64, 128, 256 and 512 px |
| `usr/share/metainfo/io.github.Universe_Horizons.Gitaverse.metainfo.xml` | `/app/share/metainfo/io.github.Universe_Horizons.Gitaverse.metainfo.xml` | The AppStream metadata |
| `usr/share/doc/gitaverse/` (deb, AppImage), `usr/share/licenses/gitaverse/` (pacman, rpm) | `/app/share/licenses/gitaverse/` | The licence files ([third-party-licences.md](third-party-licences.md)) |

flatpak-builder renames the desktop entry and the icons to the application id (`rename-desktop-file`, `rename-icon`); the other packages keep the short name `gitaverse`.

The AppImage adds its own `AppRun`, `.DirIcon` (the 512 px icon) and the top-level links to the desktop entry and icon that the AppImage format requires.

### Sizes

Measured on 2026-10-28 for version 0.0.0:

| Package | Size |
|---|---|
| deb (xz) | 33.2 MB |
| AppImage (squashfs) | 31.1 MB |
| pacman tarball (gzip) | 33.2 MB |
| rpm (zstd) | 22.6 MB |
| Flatpak, installed (binary 81 MB, git and its helpers about 29 MB) | 171 MB with the debug data; the user downloads the app without it |

## The desktop entry and the application id

- The application id is `io.github.Universe_Horizons.Gitaverse` (`identifier` in the packager metadata, the metainfo `id`, the Flatpak `id`).
- The desktop entry is a fixed file, `packaging/gitaverse.desktop`, used by every format: `Exec=gitaverse %F` (folders opened with Gitaverse arrive as command-line paths), `Icon=gitaverse`, `Categories=Development;RevisionControl;`, `StartupWMClass=gitaverse`.
- The window's application id is `gitaverse` (`APP_ID` in `crates/gitaverse-desktop/src/app.rs`, which X11 uses as `WM_CLASS` and Wayland as `app_id`). It matches the desktop entry's file name in the deb, AppImage, pacman and rpm packages, and its `StartupWMClass` everywhere, including the Flatpak, where the entry is renamed to `io.github.Universe_Horizons.Gitaverse.desktop` and keeps `StartupWMClass=gitaverse`. So the window groups under its launcher and shows its icon. Renaming the window's id and every desktop entry to `io.github.Universe_Horizons.Gitaverse` (the newer convention) is possible later; it changes the X11 `WM_CLASS` that users' window rules may rely on, so it was left for now. On X11 the window also carries the 64 px icon embedded in the binary (`WindowOptions::icon`, which GPUI applies on X11 only).
- `desktop-file-validate packaging/gitaverse.desktop` passes.

## AppStream metadata

`packaging/linux/io.github.Universe_Horizons.Gitaverse.metainfo.xml` describes the app for GNOME Software, KDE Discover and Flathub: name, summary, description, developer, categories, keywords, launchable desktop entry, binary, a minimum display size, input controls, an empty OARS content rating and the 0.0.0 development release.

`appstreamcli validate --no-net` (AppStream 1.0.2) reported one warning and one pedantic note on 2026-10-28, before the id and the URLs changed:

- `url-homepage-missing`: there was no homepage then. The file now names the repository's page as its homepage and its source (`<url type="homepage">`, `<url type="vcs-browser">`), so this warning no longer applies.
- `cid-contains-uppercase-letter`: deliberate. `io.github.Universe_Horizons.Gitaverse` keeps the capitals of the GitHub organisation (with an underscore for its hyphen) and of the app's name.

Screenshots (`<screenshots>`) are still to be added; Flathub requires them.

## App icon

The source is the delivered logo, `packaging/brand/gitaverse-logo.png` (1254 × 1254 px RGB, light art on a near-black background; [brand-brief.md §11](brand-brief.md#11-delivered-logo)). It is kept unchanged. The icons are made from it with Pillow in four steps:

1. **Black point.** The background is a noisy near-black blue (about `rgb(2, 1, 10)`, at most `rgb(9, 6, 12)`). Each channel is levelled so that its background peak (10, 7, 14) maps to 0; otherwise the whole square keeps a faint haze.
2. **Un-premultiply from black.** The art is an additive glow on black, so `alpha = max(r, g, b)` and `colour = rgb × 255 / alpha` per pixel. Composited over black this gives the original back; over any other background the glow stays a glow and no black fringe or halo is left.
3. **Crop.** To the bounding box of pixels with alpha above 6, squared, with a 2% margin on every side: a 1020 px square.
4. **Sizes.**
   - 48 px and up: a plain Lanczos downscale of the transparent master (Pillow resizes RGBA with premultiplied alpha, so no dark edges appear). The 1024 px master is the crop scaled up slightly.
   - 16, 24 and 32 px: a plain downscale of the whole logo is noise at 16 px and, being a light glow, almost disappears on light panels. These sizes therefore zoom in on the centre (the git-branch glyph and the inner ribbons: 62% of the master at 16 px, 78% at 24 and 32 px), put it on a round plate in the dark theme's background (`#04050b`), raise the colour saturation by 20% and sharpen lightly (unsharp mask, radius 0.6, 70%). The branch glyph stays readable and the icon looks the same on light and dark panels.

Every PNG is then recompressed losslessly with `optipng`. The script is not kept in the repository; the steps and numbers above are all it does.

| File | Use |
|---|---|
| `packaging/brand/gitaverse-icon-1024.png` | The transparent master (1024 px), for stores and future formats |
| `packaging/icons/<size>x<size>.png` (16 to 512) | The hicolor set the packages install; the 64 px icon is also embedded in the binary for the X11 window |
| `packaging/brand/gitaverse-icon-macos-1024.png` | The macOS master: the transparent master on a black rounded square of Apple's icon grid, made by `packaging/brand/make-macos-icon.py`. `make app` turns it into the bundle's `Gitaverse.icns` with `sips` and `iconutil` |

The committed icons total 2.0 MB (1.46 MB of it the 1024 px master; the hicolor set is 566 KB), next to the 2.0 MB source logo, plus the 0.5 MB macOS master.

Larger sizes on a light background look pale, because the dark inside of the ribbons becomes see-through; a light-theme version of the mark is part of the brand kit still to come (brand-brief.md §11). There is no Windows `.ico` yet.

## Signing

The Linux packages are **not signed** yet.

- **deb and rpm repositories** need a project signing key (OpenPGP) that signs the repository metadata (`Release`/`InRelease` for apt, `repomd.xml` and the packages for dnf). The key must be created for the project, kept outside the repository and the build machines' personal keyrings, and published with its fingerprint; nobody's personal GPG key is used. Until it exists, the packages are published unsigned with SHA-256 checksums next to them.
- **AppImage** can carry an embedded signature (`--sign` with the same project key); not done.
- **Flatpak** repositories are signed by Flathub when the app is published there; the local build here uses an unsigned repository (`no-gpg-verify`), which is only for testing.
- **pacman**: the AUR builds from the `PKGBUILD` on the user's machine; a binary repository would sign with the project key.
- **Windows** (Authenticode) signing, chosen in ADR-0006 decision 3, is deferred with that platform.
- **macOS**: the bundle that `make install` builds is signed ad hoc, so it runs on the Mac that built it. Developer ID signing and notarisation, chosen in ADR-0006 decision 3, are not set up.

## Windows and macOS

The packager metadata still lists `nsis`, `wix`, `app` and `dmg` with their settings (per-user NSIS install, macOS 11 minimum). They are untested: there is no CI and no Windows build machine at the moment. On macOS the app is built and installed with `make install`, which makes its own bundle and icon without cargo-packager ([installing.md](installing.md)). The Windows formats need an `.ico` made from the 1024 px master before they are built.

## Open items

1. **Project signing key** for the deb and rpm repositories and the AppImage signature (above).
2. **Flathub**: a from-source manifest (vendored crates, the Rust SDK extension) and screenshots in the metainfo file.
3. **Oldest glibc**: build release packages on the oldest supported distribution, or in a container of it, so the binary runs there.
4. **Updater** (ADR-0006 decision 4) and update metadata in the packages.
5. **Licence texts of the libraries the AppImage bundles** (libxkbcommon, libxcb-xkb, libXau, libXdmcp, libbsd, libmd; [third-party-licences.md](third-party-licences.md#not-inside-the-binary)).
6. **Windows** formats and icon, and a signed and notarised **macOS** dmg.
