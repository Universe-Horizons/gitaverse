/**
 * Resolution of a `ProcessSpec.executable` to an absolute file, using the child's own `PATH`
 * (nothing is inherited implicitly, so the parent's `PATH` is never consulted).
 */
import { accessSync, constants, statSync } from 'node:fs';
import { posix, win32 } from 'node:path';

import type { Platform } from '@git-averse/ports';

/** Synchronous probes, replaceable in tests. */
export interface ExecutableProbe {
  /** True when `path` is a regular file the current user may execute. */
  isExecutableFile(path: string, platform: Platform): boolean;
}

export const liveProbe: ExecutableProbe = {
  isExecutableFile(path, platform) {
    try {
      if (!statSync(path).isFile()) return false;
      if (platform !== 'win32') accessSync(path, constants.X_OK);
      return true;
    } catch {
      return false;
    }
  },
};

/** Case-insensitive on Windows, exact elsewhere. */
export function envLookup(
  env: Readonly<Record<string, string>>,
  name: string,
  platform: Platform,
): string | undefined {
  if (platform !== 'win32')
    return Object.prototype.hasOwnProperty.call(env, name) ? env[name] : undefined;
  const upper = name.toUpperCase();
  for (const [k, v] of Object.entries(env)) if (k.toUpperCase() === upper) return v;
  return undefined;
}

/**
 * Executable extensions tried on Windows for a bare name. Only `.exe` and `.com` are kept from
 * `PATHEXT`: batch files cannot be started without a shell (Node ≥ 18.20.2 refuses them).
 */
function windowsExtensions(env: Readonly<Record<string, string>>): readonly string[] {
  const raw = envLookup(env, 'PATHEXT', 'win32') ?? '.COM;.EXE';
  const exts = raw
    .split(';')
    .map((e) => e.trim().toLowerCase())
    .filter((e) => e === '.exe' || e === '.com');
  return exts.length > 0 ? exts : ['.com', '.exe'];
}

/**
 * The absolute path of `executable`, or `undefined` when it cannot be found.
 *
 * A name containing a path separator is resolved against `cwd`; a bare name is searched on the
 * `PATH` of `env` (on Windows also with `.exe`/`.com` appended when it has no extension).
 */
export function resolveExecutable(
  executable: string,
  env: Readonly<Record<string, string>>,
  cwd: string,
  platform: Platform,
  probe: ExecutableProbe = liveProbe,
): string | undefined {
  if (executable === '') return undefined;
  const path = platform === 'win32' ? win32 : posix;
  const hasSeparator = platform === 'win32' ? /[\\/]/.test(executable) : executable.includes('/');
  const candidatesFor = (base: string): readonly string[] => {
    if (platform !== 'win32' || path.extname(base) !== '') return [base];
    return windowsExtensions(env).map((ext) => base + ext);
  };
  if (hasSeparator || path.isAbsolute(executable)) {
    const absolute = path.resolve(cwd, executable);
    return candidatesFor(absolute).find((c) => probe.isExecutableFile(c, platform));
  }
  const searchPath = envLookup(env, 'PATH', platform) ?? '';
  const separator = platform === 'win32' ? ';' : ':';
  for (const rawDir of searchPath.split(separator)) {
    // Windows PATH entries may be quoted; empty POSIX entries mean the current directory, which
    // is deliberately not searched (it would let a repository plant a `git` binary).
    const dir = platform === 'win32' ? rawDir.replace(/^"(.*)"$/, '$1') : rawDir;
    if (dir === '' || !path.isAbsolute(dir)) continue;
    const found = candidatesFor(path.join(dir, executable)).find((c) =>
      probe.isExecutableFile(c, platform),
    );
    if (found !== undefined) return found;
  }
  return undefined;
}
