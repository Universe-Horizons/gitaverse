# Release Checklist

The steps to cut a release. There has been none yet.

1. [ ] Every feature of [features.md](../documentation/features.md) targeted at the version is `Done` or moved to a later one.
2. [ ] `CHANGELOG.md`: move `[Unreleased]` entries into a new `[x.y.z] - YYYY-MM-DD` section.
3. [ ] Bump version in app manifests.
4. [ ] Local Linux gate green ([ci-cd.md](../infrastructure/ci-cd.md#the-local-linux-gate)), including coverage, mutation testing and the git matrix, and the gate green on macOS; Windows is not built or tested until CI returns.
5. [ ] Smoke test installers on each OS.
6. [ ] Tag `vX.Y.Z` and push the tag.
7. [ ] Publish release with notes from the changelog.
8. [ ] Update the table in [`README.md`](README.md#released-versions).
