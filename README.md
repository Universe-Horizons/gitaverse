# Git-Averse

> A free and open-source Git GUI client — an alternative to GitKraken, with no paywalls.

**Status:** 🚧 Pre-alpha — planning and research phase. Nothing to install yet.

## Why

GitKraken is a great Git client, but many of its features (private and enterprise repositories, multiple profiles, integrations, advanced tooling) are behind a subscription. Git-Averse aims to deliver the same visual Git workflow, **free for everyone**, on Linux, Windows and macOS.

## Planned features

- Interactive commit graph that stays fast with large repositories
- Stage / unstage files, hunks and lines; commit and amend
- Branches, tags, stashes, worktrees and submodules
- Merge, rebase, interactive rebase, cherry-pick, revert, reset
- Built-in merge conflict editor
- Fetch / pull / push, clone, SSH and HTTPS credential management
- Pull requests and issues for GitHub, GitLab, Bitbucket, Azure DevOps and Gitea/Forgejo
- Command palette, fuzzy search, blame and file history
- Profiles, themes and customisable keyboard shortcuts

See the full [feature catalogue](docs/documentation/features.md) and the [roadmap](docs/management/roadmap.md).

## Project documentation

All project management lives in [`docs/`](docs/README.md) (Markdown only):

| Area | Link |
|---|---|
| Vision & roadmap | [docs/management](docs/management/) |
| Sprints | [docs/management/sprints](docs/management/sprints/README.md) |
| Versions & releases | [docs/versions](docs/versions/README.md) |
| Documentation | [docs/documentation](docs/documentation/README.md) |
| Infrastructure | [docs/infrastructure](docs/infrastructure/README.md) |
| GitKraken research | [docs/research/gitkraken](docs/research/gitkraken/README.md) |

## Development

The headless core lives in npm workspaces under [`packages/`](packages/) (TypeScript, ESM, Vitest). Requirements: Node 22 via [nvm](https://github.com/nvm-sh/nvm) (the code also supports the Node 18.20 floor), npm 10, and git ≥ 2.39 for integration tests.

```sh
nvm install && nvm use   # Node 22 from .nvmrc
npm install              # install all workspaces
npm test                 # unit, property, golden and contract tests
npm run test:int         # integration and end-to-end tests against real git
npm run check            # build, typecheck, lint, format, boundaries, traceability
```

The desktop app lives in [`apps/desktop`](apps/desktop/) (Electron + React). It implements the "Git-Averse v2" design and opens real repositories through the core (a demo repository is also built in):

```sh
npm run desktop:dev      # renderer in the browser with hot reload (http://localhost:5173)
npm run desktop:start    # build and open the Electron window, then Open folder (Ctrl+O)
```

See [desktop-ui.md](docs/documentation/desktop-ui.md). Packages are consumed from source (no build needed). Per-module commands and the workspace conventions are in [contributing.md](docs/documentation/contributing.md).

## Contributing

Contributions are welcome. See [contributing.md](docs/documentation/contributing.md).

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## Licence

_To be decided (e.g. MIT, Apache-2.0 or GPL-3.0)._

---

_Git-Averse is not affiliated with, endorsed by, or connected to GitKraken or Axosoft._
