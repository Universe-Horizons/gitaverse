# Release Checklist

1. [ ] All sprint items for the version are `Done` or moved out.
2. [ ] `CHANGELOG.md`: move `[Unreleased]` entries into a new `[x.y.z] - YYYY-MM-DD` section.
3. [ ] Bump version in app manifests.
4. [ ] Local Linux gate green ([ci-cd.md](../infrastructure/ci-cd.md#the-local-linux-gate)), including coverage, mutation testing and the git matrix; Windows and macOS are untested until CI returns.
5. [ ] Smoke test installers on each OS.
6. [ ] Tag `vX.Y.Z` and push the tag.
7. [ ] Publish release with notes from the changelog.
8. [ ] Update the table in [`README.md`](README.md#released-versions).
