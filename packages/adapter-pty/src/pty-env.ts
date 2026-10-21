/** Environment of a pty shell: an allowlist of the inherited variables plus explicit extras. */
import { AppError, err, ok, type Result } from '@git-averse/kernel';
import type { EnvPort } from '@git-averse/ports';

const exact = new Set([
  'PATH',
  'HOME',
  'USER',
  'LOGNAME',
  'SHELL',
  'LANG',
  'LANGUAGE',
  'TZ',
  'TMPDIR',
  'DISPLAY',
  'WAYLAND_DISPLAY',
  'XDG_RUNTIME_DIR',
  'XDG_DATA_DIRS',
  'XDG_CONFIG_HOME',
  'COLORTERM',
  'COMSPEC',
  'PATHEXT',
  'SYSTEMROOT',
  'SYSTEMDRIVE',
  'WINDIR',
  'USERPROFILE',
  'USERNAME',
  'USERDOMAIN',
  'APPDATA',
  'LOCALAPPDATA',
  'PROGRAMDATA',
  'PROGRAMFILES',
  'PROGRAMFILES(X86)',
  'PROGRAMW6432',
  'COMMONPROGRAMFILES',
  'ALLUSERSPROFILE',
  'TEMP',
  'TMP',
  'HOMEDRIVE',
  'HOMEPATH',
  'NUMBER_OF_PROCESSORS',
  'PROCESSOR_ARCHITECTURE',
  'OS',
]);

/** True for variable names that are passed from the host environment to the shell. */
export function isAllowedInherited(name: string, caseInsensitive: boolean): boolean {
  const n = caseInsensitive ? name.toUpperCase() : name;
  return exact.has(n) || n.startsWith('LC_');
}

function invalid(what: string): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: { key: 'pty.env.invalid', fallback: `Invalid terminal environment: ${what}.` },
  });
}

/**
 * Builds the complete shell environment. `TERM` defaults to `xterm-256color`; `extra` entries
 * win over inherited ones. Names must be non-empty, without `=` or NUL; values without NUL.
 * Error messages name only the offending variable, never a value.
 */
export function buildPtyEnv(
  env: EnvPort,
  extra: Readonly<Record<string, string>> | undefined,
): Result<Record<string, string>> {
  const win = env.platform === 'win32';
  let out: Record<string, string> = {};
  for (const [name, value] of Object.entries(env.inherited)) {
    if (isAllowedInherited(name, win) && !value.includes('\0')) out[name] = value;
  }
  out['TERM'] = 'xterm-256color';
  for (const [name, value] of Object.entries(extra ?? {})) {
    if (name === '' || name.includes('=') || name.includes('\0')) {
      return err(invalid('variable names must be non-empty and contain no "=" or NUL'));
    }
    if (typeof value !== 'string' || value.includes('\0')) {
      return err(invalid(`the value of ${name} must be a string without NUL`));
    }
    if (win) {
      for (const k of Object.keys(out)) {
        if (k.toUpperCase() === name.toUpperCase()) out = withoutKey(out, k);
      }
    }
    out[name] = value;
  }
  return ok(out);
}

function withoutKey(o: Record<string, string>, key: string): Record<string, string> {
  return Object.fromEntries(Object.entries(o).filter(([k]) => k !== key));
}
