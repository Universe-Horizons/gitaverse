# Contributing to Gitaverse

Thank you for helping. This page says how to propose a change and what a pull request needs. Everyone who takes part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Issues first

- **Bugs and ideas.** Open an issue with the form that fits, after a look at the open issues.
- **Security problems.** Never in a public issue: report them privately, as [SECURITY.md](SECURITY.md) explains.
- **Larger changes.** For a new feature or a change across several crates, open an issue before you write the code, so that the approach is agreed first. A small fix can go straight to a pull request.

## Build and test

- To build and install the app from source, follow [installing.md](docs/documentation/installing.md).
- To work on the code, the developer guide is [docs/documentation/contributing.md](docs/documentation/contributing.md): the setup, the workspace layout and the commands for one crate.
- The rules for the code are in [rust-coding-standards.md](docs/documentation/rust-coding-standards.md), and how to write and run tests is in [testing.md](docs/documentation/testing.md).

## The gate

Before you open a pull request, run the whole gate from the root of the repository:

```sh
cargo xtask check
```

It runs, in order, and stops at the first failure: formatting (`cargo fmt --all --check`), clippy with every warning treated as an error, the crate-graph and traceability checks, the docs check (every relative link and anchor in the Markdown files), the test-egress check (no test reaches a real host, runs your own `claude` or uses your keychain), and the full test suite, real-git integration and end-to-end tests included. There is no hosted CI yet, so the gate runs on your machine ([ci-cd.md](docs/infrastructure/ci-cd.md)). Say in the pull request that it passed, and on which system.

## Commits

- Commits follow [Conventional Commits](https://www.conventionalcommits.org/), with the crate's short name (without `gitaverse-`) as the scope: `feat(git-parsers): status v2 parser`, `fix(app-session): buffer events during writes`, `docs(adr): 0006 GPUI spike`. A change that spans crates takes a wider scope, such as `workspace`, or none.
- One crate per pull request where possible, with its tests and golden files ([rust-coding-standards.md §16](docs/documentation/rust-coding-standards.md#16-commits-branches-and-pull-requests)).
- A user-visible change adds an entry under `[Unreleased]` in [`CHANGELOG.md`](CHANGELOG.md), which is written for developers. If people using the app can see or feel it, it also adds a plain-words note to [`whats-new.md`](crates/gitaverse-desktop/whats-new.md), which the app shows in its "What's new" dialog.
- Every commit is signed off (below).

## Sign-off (DCO)

Gitaverse uses the [Developer Certificate of Origin](https://developercertificate.org/) (DCO) instead of a contributor licence agreement. Sign off every commit:

```sh
git commit -s
```

This adds a line with the name and email of your git identity to the commit message:

```text
Signed-off-by: Your Name <you@example.com>
```

With it you certify the DCO below for that commit. To sign off the last commit, run `git commit --amend -s`; to sign off every commit of your branch, run `git rebase --signoff main`. Pull requests with commits that are not signed off are not merged.

```text
Developer Certificate of Origin
Version 1.1

Copyright (C) 2004, 2006 The Linux Foundation and its contributors.

Everyone is permitted to copy and distribute verbatim copies of this
license document, but changing it is not allowed.


Developer's Certificate of Origin 1.1

By making a contribution to this project, I certify that:

(a) The contribution was created in whole or in part by me and I
    have the right to submit it under the open source license
    indicated in the file; or

(b) The contribution is based upon previous work that, to the best
    of my knowledge, is covered under an appropriate open source
    license and I have the right under that license to submit that
    work with modifications, whether created in whole or in part
    by me, under the same open source license (unless I am
    permitted to submit under a different license), as indicated
    in the file; or

(c) The contribution was provided directly to me by some other
    person who certified (a), (b) or (c) and I have not modified
    it.

(d) I understand and agree that this project and the contribution
    are public and that a record of the contribution (including all
    personal information I submit with it, including my sign-off) is
    maintained indefinitely and may be redistributed consistent with
    this project or the open source license(s) involved.
```

## AI-assisted contributions

Gitaverse itself is built largely with AI coding agents ([How Gitaverse is built](docs/documentation/how-gitaverse-is-built.md)), and pull requests made with AI tools are welcome too, on these terms:

- You understand, have tested and stand behind every line you submit, as if you had written it yourself. You can explain any part of it in review.
- When a substantial part of the pull request was generated, say so in its description: which tool, and for which part.
- Your sign-off covers the generated parts too: by signing off, you certify that you have the right to submit them under the project's licence.

## Licence of contributions

Gitaverse is licensed under either of

- the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>), or
- the MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>),

at your option. Contributions come in under the same terms as the project goes out ("inbound = outbound"):

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

The logo and icons are not under this licence: see [TRADEMARKS.md](TRADEMARKS.md).
