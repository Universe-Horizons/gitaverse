/**
 * `ProxyService` (F-084): proxy and custom CA settings, either for every network command this
 * core runs (per-command environment, nothing persisted) or written to git's configuration
 * (`http.proxy`, `http.sslCAInfo`) so terminals and other tools share them.
 *
 * Proxy credentials are never stored: URLs with userinfo are refused (git asks for proxy
 * credentials through the credential flow). TLS verification cannot be switched off here.
 */
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { ConfigScope } from '@git-averse/ports';

import type { RepositorySession } from '../session/index.js';

import { remoteFail } from './internal/support.js';
import type { ProxySettings } from './ports.js';

/** Proxy and CA values in git's configuration. */
export interface GitProxyConfig {
  /** `http.proxy` (effective value), or `null`. */
  readonly proxy: string | null;
  /** `http.sslCAInfo` (effective value), or `null`. */
  readonly caInfo: string | null;
}

/** A change of {@link GitProxyConfig}: `null` unsets, absent leaves the key alone. */
export interface GitProxyChange {
  readonly proxy?: string | null;
  readonly caInfo?: string | null;
}

// scheme://host[:port][/]: IPv6 literals in brackets; no userinfo, path, query or whitespace.
const proxyUrl =
  /^(https?|socks5h?|socks4a?):\/\/(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9](?:[A-Za-z0-9.-]{0,251}[A-Za-z0-9])?)(:\d{1,5})?\/?$/;
const noProxyList = /^[A-Za-z0-9.*:[\]\-_, ]{0,4096}$/;

function invalid(what: string): Result<never> {
  return remoteFail('InvalidArgument', 'proxy.invalid', 'The {what} setting is invalid.', { what });
}

/** Whether `url` is a proxy URL this core accepts (no credentials, valid port). */
export function isValidProxyUrl(url: string): boolean {
  const m = proxyUrl.exec(url);
  if (m === null) return false;
  const port = m[3];
  if (port === undefined) return true;
  const n = Number(port.slice(1));
  return n >= 1 && n <= 65_535;
}

/** Whether `path` is an absolute native path without control characters. */
function isAbsoluteFile(path: string): boolean {
  // eslint-disable-next-line no-control-regex -- control characters are what is refused
  if (path.length === 0 || path.length > 4096 || /[\x00-\x1f\x7f]/.test(path)) return false;
  return path.startsWith('/') || /^[A-Za-z]:[\\/]/.test(path) || path.startsWith('\\\\');
}

/**
 * Validates per-command settings.
 *
 * @returns Err with `InvalidArgument` (`details.what`: `url`, `noProxy`, `caInfo`).
 */
export function validateProxySettings(s: ProxySettings): Result<ProxySettings> {
  if (s.url !== undefined && !isValidProxyUrl(s.url)) return invalid('url');
  if (s.noProxy !== undefined && !noProxyList.test(s.noProxy)) return invalid('noProxy');
  if (s.caInfo !== undefined && !isAbsoluteFile(s.caInfo)) return invalid('caInfo');
  return ok(s);
}

/** Proxy and CA settings (F-084). */
export class ProxyService {
  #settings: ProxySettings | undefined;

  /** The per-command settings applied to every network command, if any. */
  current(): ProxySettings | undefined {
    return this.#settings;
  }

  /**
   * Sets (or with `null` clears) the per-command settings: `http_proxy`/`https_proxy`,
   * `no_proxy` and `GIT_SSL_CAINFO` of every later network command. Nothing is persisted.
   *
   * @returns Err with `InvalidArgument` (nothing changes).
   */
  configure(settings: ProxySettings | null): Result<void> {
    if (settings === null) {
      this.#settings = undefined;
      return ok(undefined);
    }
    const valid = validateProxySettings(settings);
    if (!valid.ok) return valid;
    const empty =
      settings.url === undefined && settings.noProxy === undefined && settings.caInfo === undefined;
    this.#settings = empty ? undefined : { ...settings };
    return ok(undefined);
  }

  /** The effective `http.proxy` and `http.sslCAInfo` of the repository. */
  async read(session: RepositorySession, o?: CallOptions): AsyncResult<GitProxyConfig> {
    const proxy = await session.engine.config.get(session.info, 'http.proxy', o);
    if (!proxy.ok) return proxy;
    const caInfo = await session.engine.config.get(session.info, 'http.sslCAInfo', o);
    if (!caInfo.ok) return caInfo;
    return ok({ proxy: proxy.value, caInfo: caInfo.value });
  }

  /**
   * Writes the values to git's configuration in `scope` (`global`: the user's, shared by every
   * repository; `local`: this repository), under the repository write lock.
   *
   * @returns Err with `InvalidArgument` (nothing is written), `Io` when the file is locked.
   */
  async write(
    session: RepositorySession,
    change: GitProxyChange,
    scope: Extract<ConfigScope, 'global' | 'local'>,
    o?: CallOptions,
  ): AsyncResult<void> {
    if (typeof change.proxy === 'string' && !isValidProxyUrl(change.proxy)) return invalid('url');
    if (typeof change.caInfo === 'string' && !isAbsoluteFile(change.caInfo))
      return invalid('caInfo');
    const config = session.engine.config;
    const apply = async (key: string, value: string | null | undefined): AsyncResult<void> => {
      if (value === undefined) return ok(undefined);
      return value === null
        ? config.unset(session.info, key, scope, o)
        : config.set(session.info, key, value, scope, o);
    };
    return session.lock.write(
      async () => {
        const p = await apply('http.proxy', change.proxy);
        if (!p.ok) return p;
        return apply('http.sslCAInfo', change.caInfo);
      },
      {
        touches: ['config'],
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        ...(o?.timeoutMs === undefined ? {} : { timeoutMs: o.timeoutMs }),
      },
    );
  }
}
