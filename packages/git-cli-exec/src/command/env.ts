/**
 * Child environment hardening (architecture.md §11, ADR-0002 amendment 2026-10-21): the
 * environment of a git child is an allowlist of inherited variables, the explicit extras of the
 * command, and pinned variables.
 */
import type { Platform } from '@git-averse/ports';

/**
 * Inherited variables that are passed to git (exact names; `*_proxy` handled separately).
 * Grouped as in the ADR-0002 amendment of 2026-10-21; any change here is a security review.
 */
export const inheritedEnvAllowlist = [
  // Process basics: locate programs, home and temporary directories, base locale.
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
  'XDG_CONFIG_HOME',
  'XDG_RUNTIME_DIR',
  // Signing: a non-default GnuPG home (gpg.program reads it).
  'GNUPGHOME',
  // SSH transport and agents.
  'SSH_AUTH_SOCK',
  'GIT_SSH',
  'GIT_SSH_COMMAND',
  'GIT_SSH_VARIANT',
  'SSH_ASKPASS',
  'SSH_ASKPASS_REQUIRE',
  // Credential prompts (a command's own askpass extra replaces the inherited one).
  'GIT_ASKPASS',
  // Graphical askpass / pinentry and desktop keyrings used by credential helpers.
  'DISPLAY',
  'WAYLAND_DISPLAY',
  'XAUTHORITY',
  'DBUS_SESSION_BUS_ADDRESS',
  // TLS trust stores (corporate CAs).
  'GIT_SSL_CAINFO',
  'GIT_SSL_CAPATH',
  'SSL_CERT_FILE',
  'SSL_CERT_DIR',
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

/**
 * Pinned when the trace opt-in is on: git redacts `Authorization` headers, cookies and
 * credential-bearing packet lines from every trace it writes. Cannot be inherited or overridden.
 */
export const traceEnv: Readonly<Record<string, string>> = Object.freeze({
  GIT_TRACE_REDACT: '1',
});

/** How the inherited environment is filtered. */
export interface EnvPolicy {
  /**
   * Opt-in for diagnostics: inherited `GIT_TRACE*` variables (`GIT_TRACE`, `GIT_TRACE2_EVENT`,
   * `GIT_TRACE_CURL`, ...) reach git, and {@link traceEnv} is pinned. Default false.
   */
  readonly inheritTrace?: boolean;
}

const proxyPattern = /^(?:http|https|ftp|all|no)_proxy$/i;

function canonical(name: string, platform: Platform): string {
  return platform === 'win32' ? name.toUpperCase() : name;
}

/** True for a git trace variable (`GIT_TRACE` and every `GIT_TRACE*` name). */
export function isTraceEnvKey(name: string, platform: Platform = 'linux'): boolean {
  return canonical(name, platform).startsWith('GIT_TRACE');
}

/** True when an inherited variable named `name` may be passed to git on `platform`. */
export function isAllowlistedEnvKey(
  name: string,
  platform: Platform = 'linux',
  policy: EnvPolicy = {},
): boolean {
  if (isTraceEnvKey(name, platform)) {
    // Opt-in only, and never the redaction switch itself (it is pinned to on).
    return policy.inheritTrace === true && !(canonical(name, platform) in traceEnv);
  }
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
 * repository-redirecting `GIT_*` variable, `GIT_TRACE*` only with the opt-in, never a value
 * containing NUL. On Windows names are matched case-insensitively and keep their spelling.
 */
export function filterInheritedEnv(
  inherited: Readonly<Record<string, string>>,
  platform: Platform = 'linux',
  policy: EnvPolicy = {},
): Readonly<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(inherited)) {
    if (v.includes('\0')) continue;
    if (isAllowlistedEnvKey(k, platform, policy)) out[k] = v;
  }
  return Object.freeze(out);
}

/** The variables pinned for a command: hardening, read-only and (with the opt-in) trace. */
export function pinnedEnvFor(
  readOnly: boolean,
  policy: EnvPolicy = {},
): Readonly<Record<string, string>> {
  return Object.freeze({
    ...pinnedEnv,
    ...(readOnly ? readOnlyEnv : {}),
    ...(policy.inheritTrace === true ? traceEnv : {}),
  });
}

/** True when `name` is a syntactically valid environment variable name for a child process. */
export function isValidEnvName(name: string): boolean {
  return name.length > 0 && !name.includes('=') && !name.includes('\0');
}
