# CI/CD

_Planned._

| Pipeline | Trigger | Steps |
|---|---|---|
| CI | Push / PR | Lint → unit tests → build (Linux, Windows, macOS) |
| Nightly | Schedule | Full build + integration tests on large test repos |
| Release | Tag `v*` | Build installers → sign → publish release |
