/**
 * The environment of a `git credential` child: the ADR-0002 (amendment 2026-10-21, architecture.md
 * §11) allowlist of inherited variables, then the caller's explicit extras, then the pinned
 * variables.
 *
 * This mirrors `git-cli-exec/src/command/env.ts`, which this package may not import. Keeping the
 * same allowlist means a helper sees the same environment here as it does when `git fetch` or
 * `git push` run it through the executor. Change both together; any change is a security review.
 */

/** Inherited variables that reach git (exact names; `*_proxy` is handled separately). */
const ALLOWLIST = [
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
  'GNUPGHOME',
  'SSH_AUTH_SOCK',
  'GIT_SSH',
  'GIT_SSH_COMMAND',
  'GIT_SSH_VARIANT',
  'SSH_ASKPASS',
  'SSH_ASKPASS_REQUIRE',
  'GIT_ASKPASS',
  'DISPLAY',
  'WAYLAND_DISPLAY',
  'XAUTHORITY',
  'DBUS_SESSION_BUS_ADDRESS',
  'GIT_SSL_CAINFO',
  'GIT_SSL_CAPATH',
  'SSL_CERT_FILE',
  'SSL_CERT_DIR',
] as const;

/** Variables pinned for every `git credential` call; they win over extras and inherited ones. */
export const PINNED_GIT_ENV: Readonly<Record<string, string>> = Object.freeze({
  GIT_TERMINAL_PROMPT: '0',
  LC_ALL: 'C',
});

const PROXY = /^(?:http|https|ftp|all|no)_proxy$/i;

/**
 * Builds the child environment. Inherited: allowlisted names only, never a value containing NUL
 * (so `GIT_DIR`, `GIT_CONFIG*`, `GIT_TRACE*`, `GIT_EXEC_PATH`, ... never redirect git). Extras
 * replace an inherited variable of the same name; pinned variables replace both. On Windows names
 * compare case-insensitively and a replaced variable is not duplicated under another casing.
 */
export function gitChildEnv(
  inherited: Readonly<Record<string, string>>,
  extras: Readonly<Record<string, string>> | undefined,
  platform: string,
): Record<string, string> {
  const fold = platform === 'win32';
  const canon = (n: string): string => (fold ? n.toUpperCase() : n);
  const allowed = new Set(ALLOWLIST.map(canon));
  const out = new Map<string, [string, string]>();
  const put = (k: string, v: string): void => {
    out.set(canon(k), [k, v]);
  };
  for (const [k, v] of Object.entries(inherited)) {
    if (v.includes('\0')) continue;
    if (allowed.has(canon(k)) || PROXY.test(k)) put(k, v);
  }
  for (const [k, v] of Object.entries(extras ?? {})) put(k, v);
  for (const [k, v] of Object.entries(PINNED_GIT_ENV)) put(k, v);
  const env: Record<string, string> = {};
  for (const [k, v] of out.values()) env[k] = v;
  return env;
}
