# Release Checklist

1. [ ] All sprint items for the version are `Done` or moved out.
2. [ ] `CHANGELOG.md`: move `[Unreleased]` entries into a new `[x.y.z] - YYYY-MM-DD` section.
3. [ ] Bump version in app manifests.
4. [ ] CI green on Linux, Windows, macOS.
5. [ ] Smoke test installers on each OS.
6. [ ] Tag `vX.Y.Z` and push the tag.
7. [ ] Publish release with notes from the changelog.
8. [ ] Update the table in [`README.md`](README.md#released-versions).
