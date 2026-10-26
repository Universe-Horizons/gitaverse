//! Gitaverse bundled-git adapter (layer L4): the 1.0 "bundled git" locator strategy (module
//! M-50, F-155).
//!
//! Port of the TypeScript package `packages/adapter-git-bundled` (`@gitaverse/adapter-git-bundled`,
//! `src/bundled-git.ts`), see `docs/management/rust-port-plan.md` (wave 3). Deviations from
//! TypeScript are listed in this crate's `PARITY.md`.
//!
//! The application ships a pinned, relocatable git per `<platform>-<arch>` under a bundle root
//! (`<root>/<platform>-<arch>/{bin/git | cmd/git.exe}`). [`BundledGitStrategy`] finds and
//! probes it with the core [`GitLocator`](gitaverse_git_exec::GitLocator), so the
//! minimum-version rule and the filtered environment are the same as for a system git. A
//! system-git toggle (`use_system_git`) and a missing, broken or mismatching bundle all yield
//! `Ok(None)`, so the next strategy of a [`LocatorChain`] (normally [`SystemGitStrategy`])
//! takes over. Only `Cancelled` and `Timeout` propagate as errors. No git binary is downloaded
//! or shipped by this crate.
//!
//! | TypeScript | Rust |
//! |---|---|
//! | `bundleRootEnvVar` | [`BUNDLE_ROOT_ENV_VAR`] |
//! | `bundleDirName`, `resolveBundledGit`, `BundleLayout` | [`bundle_dir_name`], [`resolve_bundled_git`], [`BundleLayout`] |
//! | `process.arch` (default architecture) | [`host_arch`] (Node's names) |
//! | `LocatorStrategy`, `LocateOptions` | [`LocatorStrategy`] (object-safe), [`LocateOptions`] plus `opts: &CallOptions` |
//! | `BundledGitStrategy`, `BundledGitOptions`, `BundledGitDeps` | [`BundledGitStrategy`], [`BundledGitOptions`], [`BundledGitDeps`] (= `GitLocatorDeps`) |
//! | `SystemGitStrategy`, `LocatorChain`, `defaultLocatorChain` | [`SystemGitStrategy`], [`LocatorChain`], [`default_locator_chain`] |
//! | `logger.debug` / `logger.warn` | `tracing` events with the same messages (`git.bundled.skipped`, `git.bundled.unusable`, `git.bundled.versionMismatch`) |
//!
//! The installation is exactly what the locator returns: no `GIT_EXEC_PATH` /
//! `GIT_TEMPLATE_DIR` is added, because the command builder re-filters the installation's
//! environment through the allowlist, which strips both by design. A bundle must therefore be
//! a relocatable (`RUNTIME_PREFIX`) build that finds its helpers next to the executable.

mod layout;
mod strategy;

#[cfg(test)]
mod tests;

pub use layout::{
    BUNDLE_ROOT_ENV_VAR, BundleLayout, bundle_dir_name, host_arch, platform_name,
    resolve_bundled_git,
};
pub use strategy::{
    BundledGitDeps, BundledGitOptions, BundledGitStrategy, LocateOptions, LocatorChain,
    LocatorStrategy, SystemGitStrategy, default_locator_chain,
};
