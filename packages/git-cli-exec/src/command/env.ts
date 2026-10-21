/**
 * Child environment hardening (architecture.md §11): the environment of a git child is an
 * allowlist of inherited variables, the explicit extras of the command, and pinned variables.
 */
import type { Platform } from '@git-averse/ports';

/** Inherited variables that are passed to git (exact names; `*_proxy` handled separately). */
export const inheritedEnvAllowlist = [
  'PATH',
  'HOME',
  'USERPROFILE',
  'APPDATA',
  'LOCALAPPDATA',
  'SystemRoot',
  'TEMP',
  'TMP',
  'TMPDIR',
  'LANG',
  'SSH_AUTH_SOCK',
  'XDG_CONFIG_HOME',
] as const;

/** Variables that are never inherited, whatever the allowlist says (prefix match for `*`). */
export const neverInherited = [
  'GIT_DIR',
  'GIT_WORK_TREE',
  'GIT_INDEX_FILE',
  'GIT_CONFIG*',
  'GIT_EXEC_PATH',
  'GIT_TRACE*',
  'GIT_ALTERNATE_OBJECT_DIRECTORIES',
  'GIT_OBJECT_DIRECTORY',
  'GIT_NAMESPACE',
  'GIT_COMMON_DIR',
  'GIT_CEILING_DIRECTORIES',
] as const;

/** Variables the builder always sets (they win over extras). */
export const pinnedEnv: Readonly<Record<string, string>> = Object.freeze({
  GIT_TERMINAL_PROMPT: '0',
  LC_ALL: 'C',
  GIT_FLUSH: '1',
});

/** Added for `readOnly()` commands: git skips optional lock files (e.g. the status index refresh). */
export const readOnlyEnv: Readonly<Record<string, string>> = Object.freeze({
  GIT_OPTIONAL_LOCKS: '0',
});

const proxyPattern = /^(?:http|https|ftp|all|no)_proxy$/i;

function canonical(name: string, platform: Platform): string {
  return platform === 'win32' ? name.toUpperCase() : name;
}

/** True when an inherited variable named `name` may be passed to git on `platform`. */
export function isAllowlistedEnvKey(name: string, platform: Platform = 'linux'): boolean {
  if (isNeverInherited(name, platform)) return false;
  if (proxyPattern.test(name)) return true;
  const c = canonical(name, platform);
  return inheritedEnvAllowlist.some((k) => canonical(k, platform) === c);
}

/** True for variables that redirect git (repository, index, config, tracing, exec path). */
export function isNeverInherited(name: string, platform: Platform = 'linux'): boolean {
  const c = canonical(name, platform);
  return neverInherited.some((pattern) => {
    const p = canonical(pattern, platform);
    return p.endsWith('*') ? c.startsWith(p.slice(0, -1)) : c === p;
  });
}

/**
 * The part of `inherited` that may reach a git child: allowlisted names only, never a
 * repository-redirecting `GIT_*` variable, never a value containing NUL. On Windows names are
 * matched case-insensitively and keep their original spelling.
 */
export function filterInheritedEnv(
  inherited: Readonly<Record<string, string>>,
  platform: Platform = 'linux',
): Readonly<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(inherited)) {
    if (v.includes('\0')) continue;
    if (isAllowlistedEnvKey(k, platform)) out[k] = v;
  }
  return Object.freeze(out);
}

/** True when `name` is a syntactically valid environment variable name for a child process. */
export function isValidEnvName(name: string): boolean {
  return name.length > 0 && !name.includes('=') && !name.includes('\0');
}
