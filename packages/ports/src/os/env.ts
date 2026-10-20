/** Process environment port: replaces `process.env`, `os.*` and platform checks in the core. */

/** Supported operating systems (`process.platform` values). */
export type Platform = 'linux' | 'win32' | 'darwin';

/** Read-only facts about the host process and its environment. */
export interface EnvPort {
  readonly platform: Platform;
  /** Logical CPUs available (at least 1). */
  readonly cpuCount: number;
  /** One environment variable; case-insensitive on Windows. */
  get(name: string): string | undefined;
  readonly homeDir: string;
  /** Per-user application data directory of this app (e.g. `~/.config/git-averse`). */
  readonly appDataDir: string;
  readonly tmpDir: string;
  /** Separator of `PATH`-like lists. */
  readonly pathSeparator: ':' | ';';
  /**
   * The environment the host was started with (variables with undefined values removed); the
   * base from which child process environments are built.
   */
  readonly inherited: Readonly<Record<string, string>>;
}
