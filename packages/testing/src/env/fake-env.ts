/** Configurable {@link EnvPort}. */
import type { EnvPort, Platform } from '@git-averse/ports';

/** Options of {@link FakeEnv}; every field has a platform-appropriate default. */
export interface FakeEnvOptions {
  readonly platform?: Platform;
  readonly cpuCount?: number;
  /** Environment variables (also `inherited`). */
  readonly vars?: Readonly<Record<string, string | undefined>>;
  readonly homeDir?: string;
  readonly appDataDir?: string;
  readonly tmpDir?: string;
}

const defaults: Readonly<Record<Platform, { home: string; appData: string; tmp: string }>> = {
  linux: { home: '/home/test', appData: '/home/test/.config/git-averse', tmp: '/tmp' },
  darwin: {
    home: '/Users/test',
    appData: '/Users/test/Library/Application Support/git-averse',
    tmp: '/private/tmp',
  },
  win32: {
    home: 'C:\\Users\\test',
    appData: 'C:\\Users\\test\\AppData\\Roaming\\git-averse',
    tmp: 'C:\\Users\\test\\AppData\\Local\\Temp',
  },
};

/**
 * A fixed environment. Variable lookup is case-insensitive on `win32` (the first matching
 * name wins), exact elsewhere. `set` mutates both `get` and `inherited`.
 */
export class FakeEnv implements EnvPort {
  readonly platform: Platform;
  readonly cpuCount: number;
  readonly homeDir: string;
  readonly appDataDir: string;
  readonly tmpDir: string;
  readonly pathSeparator: ':' | ';';
  readonly #vars = new Map<string, string>();

  constructor(opts: FakeEnvOptions = {}) {
    this.platform = opts.platform ?? 'linux';
    const d = defaults[this.platform];
    this.cpuCount = Math.max(1, Math.floor(opts.cpuCount ?? 4));
    this.homeDir = opts.homeDir ?? d.home;
    this.appDataDir = opts.appDataDir ?? d.appData;
    this.tmpDir = opts.tmpDir ?? d.tmp;
    this.pathSeparator = this.platform === 'win32' ? ';' : ':';
    for (const [k, v] of Object.entries(opts.vars ?? {})) if (v !== undefined) this.#vars.set(k, v);
  }

  get(name: string): string | undefined {
    const exact = this.#vars.get(name);
    if (exact !== undefined || this.platform !== 'win32') return exact;
    const lower = name.toLowerCase();
    for (const [k, v] of this.#vars) if (k.toLowerCase() === lower) return v;
    return undefined;
  }

  get inherited(): Readonly<Record<string, string>> {
    return Object.fromEntries(this.#vars);
  }

  /** Sets (or with `undefined`, removes) a variable. */
  set(name: string, value: string | undefined): void {
    if (this.platform === 'win32') {
      for (const k of [...this.#vars.keys()]) {
        if (k.toLowerCase() === name.toLowerCase()) this.#vars.delete(k);
      }
    }
    if (value === undefined) this.#vars.delete(name);
    else this.#vars.set(name, value);
  }
}
