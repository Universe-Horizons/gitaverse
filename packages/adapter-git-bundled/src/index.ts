/**
 * @git-averse/adapter-git-bundled (module M-50, F-155): the 1.0 "bundled git" locator strategy.
 *
 * The application ships a pinned, relocatable git per `<platform>-<arch>` under a bundle root
 * (`<root>/<platform>-<arch>/{bin/git | cmd/git.exe}`); `BundledGitStrategy` finds and probes
 * it with the core `GitLocator` (so the minimum-version rule and the filtered environment are
 * the same as for a system git). A system-git toggle (`useSystemGit`) and a missing, broken or
 * mismatching bundle all yield `Ok(null)` so the next strategy in a `LocatorChain` (normally
 * `SystemGitStrategy`) takes over. No git binary is downloaded or shipped by this package.
 *
 * Deviations from the plan's sketch, kept minimal:
 *
 * 1. `LocatorStrategy` is not defined by git-cli-exec (M-11), so it is declared here
 *    (`locate(o?) -> AsyncResult<GitInstallation | null>`), together with `SystemGitStrategy`
 *    and `LocatorChain` that give the "fallback order" a concrete shape.
 * 2. `locate` options extend `CallOptions` with `useSystemGit` (per-call toggle overriding the
 *    constructor option). The architecture is not part of `EnvPort`, so it is an option
 *    (default `process.arch`).
 * 3. The installation is exactly what `GitLocator` returns (same filtered `env`): no
 *    `GIT_EXEC_PATH` / `GIT_TEMPLATE_DIR` is added, because the command builder re-filters
 *    `inst.env` through the allowlist, which strips both by design. A bundle must therefore be
 *    a relocatable (`RUNTIME_PREFIX`) build that finds its helpers next to the executable.
 * 4. Result codes: a corrupt/old/mismatching bundle is logged and reported as `Ok(null)`
 *    (fallback), never as an error; only `Cancelled` and `Timeout` propagate.
 */
export {
  BundledGitStrategy,
  LocatorChain,
  SystemGitStrategy,
  bundleDirName,
  bundleRootEnvVar,
  defaultLocatorChain,
  resolveBundledGit,
  type BundleArch,
  type BundledGitDeps,
  type BundledGitOptions,
  type BundleLayout,
  type LocateOptions,
  type LocatorStrategy,
} from './bundled-git.js';
