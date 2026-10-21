/** `EnvPort` backed by `process` and `node:os`. */
import { availableParallelism, cpus, homedir, tmpdir } from 'node:os';
import { posix, win32 } from 'node:path';

import { invariant } from '@git-averse/kernel';
import type { EnvPort, Platform } from '@git-averse/ports';

/** The process facts `NodeEnv` reads; tests pass a shim to resolve paths for any platform. */
export interface ProcessShim {
  readonly platform: string;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly homedir: string;
  readonly tmpdir: string;
  readonly cpuCount: number;
}

function liveProcess(): ProcessShim {
  return {
    platform: process.platform,
    env: process.env,
    homedir: homedir(),
    tmpdir: tmpdir(),
    // availableParallelism (Node 18.14+) honours CPU affinity; cpus() can be empty in containers.
    cpuCount: typeof availableParallelism === 'function' ? availableParallelism() : cpus().length,
  };
}

/** Maps `process.platform` to a supported {@link Platform}; other POSIX systems behave like Linux. */
export function toPlatform(p: string): Platform {
  return p === 'win32' || p === 'darwin' ? p : 'linux';
}

const appNamePattern = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

/**
 * Host environment. `appDataDir` is per user and per application:
 * - Linux and other POSIX: `$XDG_CONFIG_HOME/<app>` (when absolute) or `~/.config/<app>`;
 * - Windows: `%APPDATA%\<app>` or `~\AppData\Roaming\<app>`;
 * - macOS: `~/Library/Application Support/<app>`.
 *
 * Values are read once at construction; the environment is a snapshot.
 */
export class NodeEnv implements EnvPort {
  readonly platform: Platform;
  readonly cpuCount: number;
  readonly homeDir: string;
  readonly appDataDir: string;
  readonly tmpDir: string;
  readonly pathSeparator: ':' | ';';
  readonly inherited: Readonly<Record<string, string>>;
  readonly #byUpperName: ReadonlyMap<string, string>;

  /**
   * @param appName directory name of the application (`git-averse`); letters, digits, `.`, `_`
   * and `-` only.
   * @param shim process facts; defaults to the running process (tests only pass one).
   */
  constructor(appName: string, shim: ProcessShim = liveProcess()) {
    invariant(appNamePattern.test(appName), `NodeEnv: invalid application name "${appName}"`);
    this.platform = toPlatform(shim.platform);
    this.cpuCount = Math.max(1, Math.floor(shim.cpuCount));
    this.homeDir = shim.homedir;
    this.tmpDir = shim.tmpdir;
    this.pathSeparator = this.platform === 'win32' ? ';' : ':';
    const inherited: Record<string, string> = {};
    const upper = new Map<string, string>();
    for (const [name, value] of Object.entries(shim.env)) {
      if (value === undefined) continue;
      inherited[name] = value;
      if (!upper.has(name.toUpperCase())) upper.set(name.toUpperCase(), value);
    }
    this.inherited = Object.freeze(inherited);
    this.#byUpperName = upper;
    this.appDataDir = this.#resolveAppData(appName);
  }

  /** One environment variable; the lookup ignores case on Windows. */
  get(name: string): string | undefined {
    if (this.platform === 'win32') return this.#byUpperName.get(name.toUpperCase());
    return Object.prototype.hasOwnProperty.call(this.inherited, name)
      ? this.inherited[name]
      : undefined;
  }

  #resolveAppData(appName: string): string {
    switch (this.platform) {
      case 'win32': {
        const appData = nonEmpty(this.get('APPDATA'));
        const base =
          appData !== undefined && win32.isAbsolute(appData)
            ? appData
            : win32.join(this.homeDir, 'AppData', 'Roaming');
        return win32.join(base, appName);
      }
      case 'darwin':
        return posix.join(this.homeDir, 'Library', 'Application Support', appName);
      case 'linux': {
        // XDG Base Directory spec: relative values are invalid and must be ignored.
        const xdg = nonEmpty(this.get('XDG_CONFIG_HOME'));
        const base =
          xdg !== undefined && posix.isAbsolute(xdg) ? xdg : posix.join(this.homeDir, '.config');
        return posix.join(base, appName);
      }
    }
  }
}

function nonEmpty(s: string | undefined): string | undefined {
  return s === undefined || s === '' ? undefined : s;
}
