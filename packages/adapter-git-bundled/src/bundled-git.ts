/** Bundled-git locator strategies; see index.ts for the module notes and deviations. */
import { posix, win32 } from 'node:path';

import { GitLocator, type GitInstallation } from '@git-averse/git-cli-exec';
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Logger,
} from '@git-averse/kernel';
import type { EnvPort, FileSystemPort, Platform, ProcessSpawnerPort } from '@git-averse/ports';

/** Environment variable naming the bundle root when no `bundleRoot` option is given. */
export const bundleRootEnvVar = 'GIT_AVERSE_BUNDLED_GIT';

/** Architectures a bundle can be built for. */
export type BundleArch = 'x64' | 'arm64' | 'ia32' | (string & {});

/** Options of one `locate` call. */
export interface LocateOptions extends CallOptions {
  /** Skip the bundle (user chose "use system git"); overrides the constructor option. */
  readonly useSystemGit?: boolean;
}

/** A way of finding a git installation; `Ok(null)` means "not here, try the next one". */
export interface LocatorStrategy {
  locate(o?: LocateOptions): AsyncResult<GitInstallation | null>;
}

/**
 * Files of one bundle, all absolute. A bundle must be a relocatable build (`RUNTIME_PREFIX`,
 * as Git for Windows and dugite-native ship): it finds `libexec/git-core` and its templates
 * relative to the executable, because `GIT_EXEC_PATH` / `GIT_TEMPLATE_DIR` never reach a git
 * child (the command builder's environment allowlist strips them, ADR-0002 amendment).
 */
export interface BundleLayout {
  /** `<root>/<platform>-<arch>`. */
  readonly dir: string;
  readonly executable: string;
}

/** `<platform>-<arch>` directory name of a bundle. */
export function bundleDirName(platform: Platform, arch: string): string {
  return `${platform}-${arch}`;
}

/**
 * Resolves the paths of the bundle for a platform and architecture. Pure.
 *
 * @returns undefined when `root` is empty or not absolute for the platform, or when `arch`
 * is not a plain identifier (it becomes a path segment).
 */
export function resolveBundledGit(
  platform: Platform,
  arch: string,
  root: string,
): BundleLayout | undefined {
  const p = platform === 'win32' ? win32 : posix;
  if (
    root === '' ||
    !p.isAbsolute(root) ||
    (platform === 'win32' && !/^(?:[A-Za-z]:[\\/]|\\\\)/.test(root)) ||
    !/^[A-Za-z0-9_]+$/.test(arch)
  )
    return undefined;
  const dir = p.join(root, bundleDirName(platform, arch));
  const executable =
    platform === 'win32' ? p.join(dir, 'cmd', 'git.exe') : p.join(dir, 'bin', 'git');
  return { dir, executable };
}

/** Dependencies of the strategies. */
export interface BundledGitDeps {
  readonly env: EnvPort;
  readonly fs: FileSystemPort;
  readonly spawner: ProcessSpawnerPort;
  readonly logger: Logger;
}

/** Options of {@link BundledGitStrategy}. */
export interface BundledGitOptions {
  /** Absolute bundle root; default: the `GIT_AVERSE_BUNDLED_GIT` variable. */
  readonly bundleRoot?: string;
  /** Default `process.arch`. */
  readonly arch?: BundleArch;
  /** Constructor-level system-git toggle (F-155); default false. */
  readonly useSystemGit?: boolean;
  /** Pinned git version (`major.minor[.patch]`); a bundle reporting another one is rejected. */
  readonly expectedVersion?: string;
}

function isFatal(e: AppError): boolean {
  return e.code === 'Cancelled' || e.code === 'Timeout';
}

/** Locator strategy for the git shipped with the application. */
export class BundledGitStrategy implements LocatorStrategy {
  readonly #d: BundledGitDeps;
  readonly #o: BundledGitOptions;
  readonly #locator: GitLocator;

  constructor(deps: BundledGitDeps, options: BundledGitOptions = {}) {
    this.#d = deps;
    this.#o = options;
    this.#locator = new GitLocator(deps);
  }

  /**
   * @returns Ok with the bundled installation; Ok(null) when the toggle selects system git, no
   * bundle root is configured, the bundle for this platform/architecture is absent, unusable,
   * too old or not the pinned version; Err with `Cancelled` or `Timeout`.
   */
  async locate(o?: LocateOptions): AsyncResult<GitInstallation | null> {
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    const { logger, env } = this.#d;
    if (o?.useSystemGit ?? this.#o.useSystemGit ?? false) {
      logger.debug('git.bundled.skipped', { reason: 'systemGitSelected' });
      return ok(null);
    }
    const root = this.#o.bundleRoot ?? env.get(bundleRootEnvVar);
    const arch = this.#o.arch ?? process.arch;
    const layout = root === undefined ? undefined : resolveBundledGit(env.platform, arch, root);
    if (layout === undefined) {
      logger.debug('git.bundled.skipped', { reason: 'noBundleRoot' });
      return ok(null);
    }
    const found = await this.#locator.locate(layout.executable, o);
    if (!found.ok) {
      if (isFatal(found.error)) return found;
      logger.debug('git.bundled.unusable', {
        executable: layout.executable,
        code: found.error.code,
      });
      return ok(null);
    }
    const inst = found.value;
    const pin = this.#o.expectedVersion;
    if (pin !== undefined && !matchesPin(inst, pin)) {
      logger.warn('git.bundled.versionMismatch', { expected: pin, actual: inst.version.raw });
      return ok(null);
    }
    return ok(inst);
  }
}

function matchesPin(inst: GitInstallation, pin: string): boolean {
  const m = /^(\d+)\.(\d+)(?:\.(\d+))?$/.exec(pin);
  if (m === null) return false;
  const want = { major: Number(m[1]), minor: Number(m[2]), patch: Number(m[3] ?? 0) };
  const v = inst.version;
  return v.major === want.major && v.minor === want.minor && v.patch === want.patch;
}

/** The system git (PATH, then well-known locations), optionally at an explicit path. */
export class SystemGitStrategy implements LocatorStrategy {
  readonly #locator: GitLocator;
  readonly #preferred: string | undefined;

  constructor(deps: BundledGitDeps, preferredPath?: string) {
    this.#locator = new GitLocator(deps);
    this.#preferred = preferredPath;
  }

  /** @returns Ok(null) when no suitable system git exists; Err for `Cancelled`/`Timeout`. */
  async locate(o?: LocateOptions): AsyncResult<GitInstallation | null> {
    const r = await this.#locator.locate(this.#preferred, o);
    if (r.ok) return r;
    return isFatal(r.error) ? r : ok(null);
  }
}

/** Tries strategies in order; the first non-null installation wins. */
export class LocatorChain implements LocatorStrategy {
  readonly #strategies: readonly LocatorStrategy[];

  constructor(strategies: readonly LocatorStrategy[]) {
    this.#strategies = strategies;
  }

  async locate(o?: LocateOptions): AsyncResult<GitInstallation | null> {
    for (const s of this.#strategies) {
      if (o?.signal?.aborted === true) return err(AppError.cancelled());
      const r = await s.locate(o);
      if (!r.ok || r.value !== null) return r;
    }
    return ok(null);
  }
}

/** The default order of F-155: the bundled git (unless toggled off), then the system git. */
export function defaultLocatorChain(
  deps: BundledGitDeps,
  options: BundledGitOptions = {},
): LocatorStrategy {
  return new LocatorChain([new BundledGitStrategy(deps, options), new SystemGitStrategy(deps)]);
}
