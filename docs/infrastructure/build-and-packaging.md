# Build & Packaging

Builds use cargo; packaging uses cargo-packager 0.11 as a command-line tool ([ADR-0006](../management/decisions/0006-gpui-spike.md) decision 3). Commands are in [desktop-ui.md § Package](../documentation/desktop-ui.md#package). The Linux packages, the release profile and the app icons are described in [packaging.md](../documentation/packaging.md); signing, notarisation and the updater are not set up yet.

| OS | Formats |
|---|---|
| Linux | AppImage, `.deb`, `.rpm` (`cargo-generate-rpm`), Flatpak (own manifest) |
| Windows | NSIS `.exe` and WiX `.msi` installers, winget |
| macOS | `.app` and `.dmg` (x64 and arm64), Homebrew cask |
