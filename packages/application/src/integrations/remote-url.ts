/**
 * Remote URL parsing for hosting integrations: which host and repository a git remote URL
 * names, for every URL form git accepts (`https://`, `http://`, `ssh://`, `git://`,
 * `git+ssh://` and the scp-like `user@host:path`). Local paths and `file://` URLs are not
 * hosted and yield `undefined`.
 */
import { hasControlChar, hostName, normalizeHost, sameText } from './internal/support.js';
import type { HostedRepoId, ProviderFactory, RemotePathInput } from './ports.js';

/** A remote URL reduced to what matching needs. Userinfo (and any password) is dropped. */
export interface ParsedRemoteUrl {
  readonly scheme: RemotePathInput['scheme'];
  /** Lower case, default port removed (`github.com`, `git.example.com:7999`). */
  readonly host: string;
  /** Without leading/trailing `/` and `.git`, percent-decoded (`acme/app`, `group/sub/app`). */
  readonly path: string;
}

const schemeUrl = /^([a-z][a-z0-9+.-]*):\/\/([^/?#]*)([^?#]*)/i;
/** scp-like syntax: `[user@]host:path`, where no `/` comes before the first `:`. */
const scpLike = /^(?:([^@/:]+)@)?(\[[^\]]+\]|[^/:@\s]+):(?!\/\/)(.*)$/;
/** `C:\x`, `C:/x`, `C:` (DOS drive prefix: git treats these as local paths). */
const dosDrive = /^[a-z]:(?:[\\/]|$)/i;

function cleanPath(raw: string): string | undefined {
  let decoded: string;
  try {
    decoded = decodeURIComponent(raw);
  } catch {
    return undefined;
  }
  if (hasControlChar(decoded)) return undefined;
  let p = decoded.replace(/\\/g, '/').replace(/\/{2,}/g, '/');
  p = p.replace(/^\/+/, '').replace(/^~[^/]*\/?/, '');
  p = p.replace(/\/+$/, '');
  if (p.toLowerCase().endsWith('.git')) p = p.slice(0, -4);
  p = p.replace(/\/+$/, '');
  if (p.length === 0) return undefined;
  if (p.split('/').some((s) => s === '.' || s === '..' || s.length === 0)) return undefined;
  return p;
}

function schemeOf(s: string): ParsedRemoteUrl['scheme'] | undefined {
  switch (s.toLowerCase()) {
    case 'https':
      return 'https';
    case 'http':
      return 'http';
    case 'ssh':
    case 'git+ssh':
    case 'ssh+git':
      return 'ssh';
    case 'git':
      return 'git';
    default:
      return undefined;
  }
}

function validHost(host: string): boolean {
  if (host.length === 0 || host.length > 255) return false;
  if (host.startsWith('[')) return /^\[[0-9a-f:.]+\](?::\d{1,5})?$/i.test(host);
  return /^[\p{L}\p{N}._-]+(?::\d{1,5})?$/u.test(host);
}

/**
 * Parses a git remote URL. Credentials in the URL are ignored (never returned).
 *
 * @returns `undefined` for local paths, `file://`, unknown schemes and malformed URLs.
 */
export function parseRemoteUrl(url: string): ParsedRemoteUrl | undefined {
  const text = url.trim();
  if (text.length === 0 || text.length > 4096) return undefined;
  const m = schemeUrl.exec(text);
  if (m !== null) {
    const scheme = schemeOf(m[1] ?? '');
    if (scheme === undefined) return undefined;
    const authority = m[2] ?? '';
    const at = authority.lastIndexOf('@');
    const host = normalizeHost(at < 0 ? authority : authority.slice(at + 1));
    if (!validHost(host)) return undefined;
    const path = cleanPath(m[3] ?? '');
    return path === undefined ? undefined : { scheme, host, path };
  }
  if (dosDrive.test(text) || text.startsWith('/') || text.startsWith('.')) return undefined;
  const s = scpLike.exec(text);
  if (s === null) return undefined;
  const host = normalizeHost(s[2] ?? '');
  if (!validHost(host)) return undefined;
  const path = cleanPath(s[3] ?? '');
  return path === undefined ? undefined : { scheme: 'ssh', host, path };
}

/** The generic layout: everything before the last segment is the owner. */
export function genericRepoId(input: RemotePathInput): HostedRepoId | undefined {
  const slash = input.path.lastIndexOf('/');
  if (slash <= 0) return undefined;
  return { host: input.host, owner: input.path.slice(0, slash), name: input.path.slice(slash + 1) };
}

/** The repository a remote URL names, using the factory's layout when it has one. */
export function repoIdOfRemote(
  url: string,
  factory?: Pick<ProviderFactory, 'parseRemotePath'>,
): HostedRepoId | undefined {
  const parsed = parseRemoteUrl(url);
  if (parsed === undefined) return undefined;
  const custom = factory?.parseRemotePath;
  return custom === undefined ? genericRepoId(parsed) : custom.call(factory, parsed);
}

/**
 * Whether two ids name the same repository: host names compared without port (ssh and https
 * of one server differ only by port), owner and name case-insensitively.
 */
export function sameRepo(a: HostedRepoId, b: HostedRepoId): boolean {
  return (
    hostName(normalizeHost(a.host)) === hostName(normalizeHost(b.host)) &&
    sameText(a.owner, b.owner) &&
    sameText(a.name, b.name)
  );
}

/** `owner/name`. */
export function repoFullName(id: HostedRepoId): string {
  return `${id.owner}/${id.name}`;
}
