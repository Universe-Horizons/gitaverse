/**
 * Validation of caller input before it becomes git argv: remote names, URLs, refspecs, ref
 * patterns, sparse paths, proxy settings and the askpass environment. Everything here is pure.
 */
import { parseRefName, parseRepoRelativePath } from '@git-averse/domain';
import { AppError, REDACTED, err, ok, redact, type Result } from '@git-averse/kernel';

import type { ProxySettings } from '../types.js';

// Control characters (including TAB, CR, LF) and DEL.
// eslint-disable-next-line no-control-regex
const controlChars = /[\u0000-\u001f\u007f]/;

/** Upper bound of a URL or refspec (git has none; ours keeps argv and logs reasonable). */
export const maxArgLength = 4096;

/** `InvalidArgument` raised by the remote engine before git runs. */
export function invalid(
  key: string,
  fallback: string,
  params?: Readonly<Record<string, string | number>>,
  details?: Readonly<Record<string, unknown>>,
): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: { key: `error.remote.${key}`, fallback, ...(params === undefined ? {} : { params }) },
    ...(details === undefined ? {} : { details }),
  });
}

function basicText(value: unknown, what: string): Result<string> {
  if (typeof value !== 'string' || value === '') {
    return err(invalid('empty', 'The {what} is empty.', { what }));
  }
  if (value.length > maxArgLength) {
    return err(invalid('tooLong', 'The {what} is too long.', { what }));
  }
  if (controlChars.test(value)) {
    return err(invalid('control', 'The {what} contains a control character.', { what }));
  }
  if (value.startsWith('-')) {
    return err(invalid('dash', 'The {what} must not start with "-".', { what }));
  }
  return ok(value);
}

/**
 * A remote name as git accepts it (`refs/remotes/<name>/x` is a valid ref name), never starting
 * with `-`, without whitespace.
 */
export function checkRemoteName(name: unknown): Result<string> {
  const base = basicText(name, 'remote name');
  if (!base.ok) return base;
  const n = base.value;
  if (/\s/.test(n) || !parseRefName(`refs/remotes/${n}/x`).ok) {
    return err(invalid('remoteName', '"{name}" is not a valid remote name.', { name: n }));
  }
  return ok(n);
}

/** True when `url` uses `<transport>::<address>` remote-helper syntax. */
function helperTransport(url: string): string | undefined {
  const m = /^([A-Za-z][A-Za-z0-9+.-]*)::/.exec(url);
  return m?.[1]?.toLowerCase();
}

/** Remote helpers that run arbitrary commands or read from file descriptors. */
const forbiddenTransports: ReadonlySet<string> = new Set(['ext', 'fd']);

/**
 * A remote URL or local path that may be passed to git.
 *
 * Refused (InvalidArgument): empty, control characters, a leading `-`, the `ext::`/`fd::`
 * transports (they run programs), and any `scheme://userinfo@` URL: credentials must come from
 * askpass or the credential store (`details.reason: 'urlUserinfo'`). The one exception is a bare
 * user name on an SSH-family URL (`ssh://git@host:7999/x`, also `git+ssh://`, `ssh+git://`),
 * which is the SSH login and which `redact()` keeps. Over HTTPS even a user name alone is
 * refused, because hosts accept a token as the user name; omit it and let askpass ask.
 */
export function checkUrl(url: unknown): Result<string> {
  const base = basicText(url, 'URL');
  if (!base.ok) return base;
  const u = base.value;
  const transport = helperTransport(u);
  if (transport !== undefined && forbiddenTransports.has(transport)) {
    return err(invalid('transport', 'The "{transport}" transport is not allowed.', { transport }));
  }
  if (/^\s/.test(u)) return err(invalid('space', 'The URL starts with white space.'));
  const userinfo = /^([A-Za-z][A-Za-z0-9+.-]*):\/\/([^/?#@\s]*)@/.exec(u);
  if (userinfo !== null && !sshUser(userinfo[1] ?? '', userinfo[2] ?? '')) {
    return err(
      invalid(
        'urlUserinfo',
        'Credentials or a user name must not be embedded in the URL.',
        undefined,
        { reason: 'urlUserinfo' },
      ),
    );
  }
  if (redactString(u) !== u) {
    return err(
      invalid('urlSecret', 'The URL contains a credential.', undefined, {
        reason: 'urlSecret',
      }),
    );
  }
  return ok(u);
}

/** A bare login name on an SSH-family URL (`ssh://git@host:7999/x`): not a credential. */
function sshUser(scheme: string, userinfo: string): boolean {
  return /^(?:ssh|git\+ssh|ssh\+git)$/i.test(scheme) && userinfo !== '' && !userinfo.includes(':');
}

/** A configured remote name, or else a URL. */
export function checkRemoteOrUrl(value: unknown): Result<string> {
  const asName = checkRemoteName(value);
  if (asName.ok && !/[:/\\]/.test(asName.value)) return asName;
  return checkUrl(value);
}

function redactString(s: string): string {
  const r = redact(s);
  return typeof r === 'string' ? r : REDACTED;
}

/**
 * Hides the password of a configured URL (`scheme://user:pass@` → `scheme://user:[REDACTED]@`)
 * and any registered secret, keeping the user name visible.
 */
export function displayUrl(url: string): { readonly url: string; readonly credentials: boolean } {
  const m = /^([A-Za-z][A-Za-z0-9+.-]*:\/\/)([^/?#@\s]*)@(.*)$/s.exec(url);
  if (m === null) {
    const r = redactString(url);
    return { url: r, credentials: r !== url };
  }
  const [, scheme = '', userinfo = '', rest = ''] = m;
  const colon = userinfo.indexOf(':');
  const user = colon < 0 ? userinfo : userinfo.slice(0, colon);
  const shown = colon < 0 ? user : `${user}:${REDACTED}`;
  const tail = redactString(rest);
  return { url: `${scheme}${shown}@${tail}`, credentials: true };
}

const oidLike = /^[0-9a-fA-F]{4,64}$/;

/** One side of a refspec (empty allowed: deletion / remote HEAD). */
function checkRefSide(side: string, allowPattern: boolean): boolean {
  if (side === '' || side === 'HEAD' || oidLike.test(side)) return true;
  if (side.startsWith('-')) return false;
  const full = side.startsWith('refs/') ? side : `refs/heads/${side}`;
  return parseRefName(full, { allowPattern }).ok;
}

/**
 * A fetch or push refspec: `[+|^]<src>[:<dst>]`. Each side is a ref name, `HEAD`, an object id
 * or (with a `*`) a pattern; both sides must agree on having a pattern.
 */
export function checkRefspec(spec: unknown): Result<string> {
  const base = basicText(spec, 'refspec');
  if (!base.ok) return base;
  const s = base.value;
  const body = s.startsWith('+') || s.startsWith('^') ? s.slice(1) : s;
  const colon = body.indexOf(':');
  const src = colon < 0 ? body : body.slice(0, colon);
  const dst = colon < 0 ? undefined : body.slice(colon + 1);
  const patterns = [src, dst ?? ''].filter((x) => x.includes('*')).length;
  const pattern = patterns > 0;
  const okSides =
    body !== '' &&
    body !== ':' &&
    !/\s/.test(body) &&
    dst?.includes(':') !== true &&
    checkRefSide(src, pattern) &&
    (dst === undefined || checkRefSide(dst, pattern)) &&
    (dst === undefined || dst === '' || patterns !== 1) &&
    !(s.startsWith('^') && dst !== undefined);
  if (!okSides) {
    return err(invalid('refspec', '"{refspec}" is not a valid refspec.', { refspec: s }));
  }
  return ok(s);
}

/** A remote ref name or short name (lease refs, delete targets, ls-remote patterns). */
export function checkRemoteRef(ref: unknown, allowPattern = false): Result<string> {
  const base = basicText(ref, 'reference');
  if (!base.ok) return base;
  if (/\s|:/.test(base.value) || !checkRefSide(base.value, allowPattern)) {
    return err(invalid('ref', '"{ref}" is not a valid reference.', { ref: base.value }));
  }
  return ok(base.value);
}

/** A branch or tag short name for `clone --branch`. */
export function checkBranchName(name: unknown): Result<string> {
  const base = basicText(name, 'branch name');
  if (!base.ok) return base;
  if (/\s/.test(base.value) || !parseRefName(`refs/heads/${base.value}`).ok) {
    return err(invalid('branch', '"{name}" is not a valid branch name.', { name: base.value }));
  }
  return ok(base.value);
}

/** A positive safe integer (depth, blob limit). */
export function checkPositiveInt(value: unknown, what: string): Result<number> {
  if (typeof value === 'number' && Number.isSafeInteger(value) && value > 0) return ok(value);
  return err(invalid('positive', 'The {what} must be a positive integer.', { what }));
}

/**
 * Sparse-checkout cone directories: repository-relative, forward slashes, no `..`, no
 * newline (they travel on stdin, one per line). Leading/trailing slashes are removed.
 */
export function checkSparsePaths(paths: readonly unknown[]): Result<readonly string[]> {
  if (paths.length === 0) {
    return err(invalid('sparseEmpty', 'Sparse checkout needs at least one directory.'));
  }
  const out: string[] = [];
  for (const p of paths) {
    if (typeof p !== 'string' || controlChars.test(p)) {
      return err(invalid('sparsePath', 'A sparse checkout directory is invalid.'));
    }
    const trimmed = p.replace(/^\/+|\/+$/g, '');
    const parsed = parseRepoRelativePath(trimmed);
    if (!parsed.ok || trimmed.startsWith('-')) {
      return err(
        invalid('sparsePath', '"{path}" is not a valid sparse checkout directory.', { path: p }),
      );
    }
    out.push(parsed.value);
  }
  return ok(out);
}

/** Names of the environment variables an askpass session may set. */
export const askpassEnvKeys: ReadonlySet<string> = new Set([
  'GIT_ASKPASS',
  'SSH_ASKPASS',
  'SSH_ASKPASS_REQUIRE',
  'GIT_AVERSE_ASKPASS_SOCKET',
  'GIT_AVERSE_ASKPASS_TOKEN',
]);

/** The askpass environment, refused when it names anything else (no env injection). */
export function checkAskpassEnv(
  env: Readonly<Record<string, string>>,
): Result<Readonly<Record<string, string>>> {
  for (const [k, v] of Object.entries(env)) {
    if (!askpassEnvKeys.has(k) || typeof v !== 'string' || v.includes('\0')) {
      return err(
        invalid('askpassEnv', 'The askpass environment variable {name} is not allowed.', {
          name: k,
        }),
      );
    }
  }
  return ok(env);
}

/** Proxy and CA settings as environment variables (`http_proxy`, `https_proxy`, ...). */
export function proxyEnv(p: ProxySettings): Result<Readonly<Record<string, string>>> {
  const env: Record<string, string> = {};
  if (p.url !== undefined) {
    const base = basicText(p.url, 'proxy URL');
    if (!base.ok) return base;
    if (!/^(?:https?|socks5h?|socks4a?):\/\/[^/?#@\s]+(?::\d+)?\/?$/i.test(base.value)) {
      return err(
        invalid('proxyUrl', 'The proxy URL must be scheme://host:port without credentials.'),
      );
    }
    env['http_proxy'] = base.value;
    env['https_proxy'] = base.value;
  }
  if (p.noProxy !== undefined) {
    const base = basicText(p.noProxy, 'no-proxy list');
    if (!base.ok) return base;
    env['no_proxy'] = base.value;
  }
  if (p.caInfo !== undefined) {
    const base = basicText(p.caInfo, 'CA bundle path');
    if (!base.ok) return base;
    env['GIT_SSL_CAINFO'] = base.value;
  }
  return ok(env);
}
