# How Gitaverse is built

Who builds Gitaverse, how, and what every change goes through before it lands.

## Directed by a person, written largely by agents

Gitaverse is directed by its maintainer, Jose Garcia ([@Jose082](https://github.com/Jose082)), who decides what to build and how. Most of the code, the tests and these docs were written under his direction by AI coding agents in [Claude Code](https://claude.com/claude-code). Every commit in the history so far carries a `Co-Authored-By: Claude` line that says so.

The work started on 2026-10-20. The headless core was first written in TypeScript in two rounds of waves, with one agent building each module and another reviewing it. It was then ported to Rust crate by crate, and the TypeScript tree was retired on 2026-10-27. The plans of that time are the [implementation plan](../management/implementation-plan.md) and the [Rust port plan](../management/rust-port-plan.md), whose tables the checks still read; the round reports and sprint notes are in the [archive](../archive/README.md); and each crate's `PARITY.md` records what its port covered. Some of these pages say which agents built and reviewed which part; they stay as they were written, as the record of how the project was made.

## The gate

Every change, whoever wrote it, passes the same gate before it is committed: `cargo xtask check`.

| Step | What it checks |
|---|---|
| Formatting | `cargo fmt --all --check` |
| Lints | clippy on every crate and target, every warning an error: `clippy::pedantic`, no `unsafe`, no `unwrap` or `panic!` in library code ([rust-coding-standards.md §2](rust-coding-standards.md#2-lints)) |
| Crate graph | Every crate depends only on what the [crate dependency table](../management/rust-port-plan.md#3-crate-dependency-graph) allows, and the pure crates do no I/O |
| Traceability | Every planned feature up to the current version has an owner |
| Docs | Every relative link and anchor of every Markdown file resolves |
| Test egress | No test reaches a real host, the Anthropic API, the user's own `claude` or the keychain |
| Tests | The whole suite, more than 10,000 tests: unit, property, golden, contract, real-git integration and end to end |

On top of that, coverage minimums, mutation scores and the oldest and newest supported git are checked before a release and after changes to the crates they cover ([ci-cd.md](../infrastructure/ci-cd.md)). There is no hosted CI yet: the gate runs locally.

## Reviews

Every change is also reviewed independently, by a reviewer that did not write it, and the findings are fixed before the change is done. Commits such as `fix(ui-imagination): address the final review` carry those fixes. The decisions behind the design are recorded as [ADRs](../management/decisions/README.md).

## Your contributions

Pull requests from people are welcome, made with AI tools or without. The rules, and the policy for AI-assisted pull requests, are in [CONTRIBUTING.md](../../CONTRIBUTING.md#ai-assisted-contributions).
