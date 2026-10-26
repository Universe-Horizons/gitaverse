//! Locator strategies: the bundled git, the system git and the chain that tries them in order.
//! Port of `BundledGitStrategy`, `SystemGitStrategy`, `LocatorChain` and `defaultLocatorChain`
//! in `bundled-git.ts`.

use std::sync::Arc;

use gitaverse_git_exec::{GitInstallation, GitLocator, GitLocatorDeps};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::EnvPort;

use crate::layout::{BUNDLE_ROOT_ENV_VAR, host_arch, resolve_bundled_git};

/// Dependencies of the strategies (TS `BundledGitDeps`): the locator's ports and environment
/// policy. Logging goes through `tracing`, so there is no logger field.
pub type BundledGitDeps = GitLocatorDeps;

/// Options of one `locate` call (TS `LocateOptions` without the `CallOptions` part, which is
/// the separate `opts` parameter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LocateOptions {
    /// Skip the bundle (the user chose "use system git"); overrides the constructor option.
    pub use_system_git: Option<bool>,
}

impl LocateOptions {
    /// Options with the per-call system-git toggle set to `on`.
    pub fn use_system_git(on: bool) -> Self {
        Self {
            use_system_git: Some(on),
        }
    }
}

/// A way of finding a git installation; `Ok(None)` means "not here, try the next one".
///
/// Declared here, as in TypeScript (it is a strategy of this adapter, not a port). Object-safe
/// so a [`LocatorChain`] can hold any mix of strategies.
pub trait LocatorStrategy: Send + Sync {
    /// Looks for an installation.
    ///
    /// # Errors
    ///
    /// Implementation-defined; the strategies of this crate return only `Cancelled` and
    /// `Timeout` and report every other failure as `Ok(None)`.
    fn locate<'a>(
        &'a self,
        o: LocateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitInstallation>>>;
}

/// Options of [`BundledGitStrategy`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BundledGitOptions {
    /// Absolute bundle root; default: the `GITAVERSE_BUNDLED_GIT` variable.
    pub bundle_root: Option<String>,
    /// Architecture under Node's names; default [`host_arch`].
    pub arch: Option<String>,
    /// Constructor-level system-git toggle (F-155); default false.
    pub use_system_git: bool,
    /// Pinned git version (`major.minor[.patch]`); a bundle reporting another one is rejected.
    pub expected_version: Option<String>,
}

fn is_fatal(e: &AppError) -> bool {
    matches!(e.code(), ErrorCode::Cancelled | ErrorCode::Timeout)
}

/// `^(\d+)\.(\d+)(?:\.(\d+))?$` against the installation's version (a missing patch is 0).
pub(crate) fn matches_pin(inst: &GitInstallation, pin: &str) -> bool {
    let parts: Vec<&str> = pin.split('.').collect();
    if !(2..=3).contains(&parts.len())
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    // A number beyond u32 cannot equal a version field (they are u32).
    let want: Vec<Option<u32>> = parts.iter().map(|p| p.parse::<u32>().ok()).collect();
    let v = &inst.version;
    let patch = want.get(2).copied().unwrap_or(Some(0));
    want.first().copied().flatten() == Some(v.major)
        && want.get(1).copied().flatten() == Some(v.minor)
        && patch == Some(v.patch)
}

/// Locator strategy for the git shipped with the application.
#[derive(Clone)]
pub struct BundledGitStrategy {
    env: Arc<dyn EnvPort>,
    o: BundledGitOptions,
    locator: GitLocator,
}

impl std::fmt::Debug for BundledGitStrategy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BundledGitStrategy")
            .field("platform", &self.env.platform())
            .field("options", &self.o)
            .finish_non_exhaustive()
    }
}

impl BundledGitStrategy {
    /// A strategy over `deps` with `options`.
    pub fn new(deps: BundledGitDeps, options: BundledGitOptions) -> Self {
        Self {
            env: Arc::clone(&deps.env),
            o: options,
            locator: GitLocator::new(deps),
        }
    }

    /// The bundled installation.
    ///
    /// Returns `Ok(None)` when the toggle selects the system git, no bundle root is configured
    /// (or it is not absolute), or the bundle for this platform and architecture is absent,
    /// unusable, too old or not the pinned version. The installation is exactly what
    /// [`GitLocator`] returns (the same filtered environment, no `GIT_EXEC_PATH`).
    ///
    /// # Errors
    ///
    /// `Cancelled` (also when `opts.cancel` is already cancelled) or `Timeout` (the
    /// `git --version` probe ran past its deadline).
    pub async fn locate(
        &self,
        o: LocateOptions,
        opts: &CallOptions,
    ) -> Result<Option<GitInstallation>> {
        opts.cancel.check()?;
        if o.use_system_git.unwrap_or(self.o.use_system_git) {
            tracing::debug!(reason = "systemGitSelected", "git.bundled.skipped");
            return Ok(None);
        }
        let root = self
            .o
            .bundle_root
            .clone()
            .or_else(|| self.env.get(BUNDLE_ROOT_ENV_VAR));
        let arch = self.o.arch.as_deref().unwrap_or_else(|| host_arch());
        let layout = root
            .as_deref()
            .and_then(|root| resolve_bundled_git(self.env.platform(), arch, root));
        let Some(layout) = layout else {
            tracing::debug!(reason = "noBundleRoot", "git.bundled.skipped");
            return Ok(None);
        };
        let inst = match self.locator.locate(Some(&layout.executable), opts).await {
            Ok(inst) => inst,
            Err(e) if is_fatal(&e) => return Err(e),
            Err(e) => {
                tracing::debug!(
                    executable = layout.executable.as_str(),
                    code = e.code().as_str(),
                    "git.bundled.unusable"
                );
                return Ok(None);
            }
        };
        if let Some(pin) = &self.o.expected_version
            && !matches_pin(&inst, pin)
        {
            tracing::warn!(
                expected = pin.as_str(),
                actual = inst.version.raw.as_str(),
                "git.bundled.versionMismatch"
            );
            return Ok(None);
        }
        Ok(Some(inst))
    }
}

impl LocatorStrategy for BundledGitStrategy {
    fn locate<'a>(
        &'a self,
        o: LocateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitInstallation>>> {
        Box::pin(BundledGitStrategy::locate(self, o, opts))
    }
}

/// The system git (`PATH`, then the well-known locations), optionally at an explicit path.
#[derive(Debug, Clone)]
pub struct SystemGitStrategy {
    locator: GitLocator,
    preferred: Option<String>,
}

impl SystemGitStrategy {
    /// A strategy over `deps`; `preferred_path` is the only candidate when given (an explicit
    /// choice never silently falls back, as in [`GitLocator::locate`]).
    pub fn new(deps: BundledGitDeps, preferred_path: Option<String>) -> Self {
        Self {
            locator: GitLocator::new(deps),
            preferred: preferred_path,
        }
    }

    /// The system installation; `Ok(None)` when no suitable system git exists. The toggle in
    /// `o` does not apply to the system git.
    ///
    /// # Errors
    ///
    /// `Cancelled` or `Timeout`.
    pub async fn locate(
        &self,
        _o: LocateOptions,
        opts: &CallOptions,
    ) -> Result<Option<GitInstallation>> {
        match self.locator.locate(self.preferred.as_deref(), opts).await {
            Ok(inst) => Ok(Some(inst)),
            Err(e) if is_fatal(&e) => Err(e),
            Err(_) => Ok(None),
        }
    }
}

impl LocatorStrategy for SystemGitStrategy {
    fn locate<'a>(
        &'a self,
        o: LocateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitInstallation>>> {
        Box::pin(SystemGitStrategy::locate(self, o, opts))
    }
}

/// Tries strategies in order; the first installation wins.
#[derive(Clone, Default)]
pub struct LocatorChain {
    strategies: Vec<Arc<dyn LocatorStrategy>>,
}

impl std::fmt::Debug for LocatorChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocatorChain")
            .field("strategies", &self.strategies.len())
            .finish()
    }
}

impl LocatorChain {
    /// A chain over `strategies`, tried in this order.
    pub fn new(strategies: Vec<Arc<dyn LocatorStrategy>>) -> Self {
        Self { strategies }
    }

    /// The first installation a strategy finds; `Ok(None)` when none finds one (or the chain
    /// is empty). The first error stops the chain.
    ///
    /// # Errors
    ///
    /// `Cancelled` when `opts.cancel` is cancelled before a strategy runs, or the first error
    /// a strategy returns.
    pub async fn locate(
        &self,
        o: LocateOptions,
        opts: &CallOptions,
    ) -> Result<Option<GitInstallation>> {
        for s in &self.strategies {
            opts.cancel.check()?;
            if let Some(inst) = s.locate(o, opts).await? {
                return Ok(Some(inst));
            }
        }
        Ok(None)
    }
}

impl LocatorStrategy for LocatorChain {
    fn locate<'a>(
        &'a self,
        o: LocateOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitInstallation>>> {
        Box::pin(LocatorChain::locate(self, o, opts))
    }
}

/// The default order of F-155: the bundled git (unless toggled off), then the system git.
pub fn default_locator_chain(deps: BundledGitDeps, options: BundledGitOptions) -> LocatorChain {
    LocatorChain::new(vec![
        Arc::new(BundledGitStrategy::new(deps.clone(), options)),
        Arc::new(SystemGitStrategy::new(deps, None)),
    ])
}
