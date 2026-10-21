/**
 * Azure DevOps naming: which hosts belong to the service, how remote paths map to
 * `{ host, owner: '<organisation>/<project>', name }` and where a repository lives in the REST API.
 *
 * Owner layout: `org/project` on Azure DevOps Services (`dev.azure.com`) and `collection/project`
 * on Azure DevOps Server (the collection's virtual directory comes from `ProviderContext.baseUrl`).
 */
import type { HostedRepoId, RemotePathInput } from './hosting-types.js';

/** The canonical SaaS host every legacy spelling is normalised to. */
export const azureHost = 'dev.azure.com';

/** Labels of `*.visualstudio.com` that are Microsoft sites, not organisations. */
const reservedVsLabels: ReadonlySet<string> = new Set([
  'code',
  'marketplace',
  'www',
  'docs',
  'learn',
  'azure',
  'app',
  'login',
  'vsblob',
  'visualstudio',
]);

/** Lower-cases `host` and drops the default HTTPS port. */
export function normalizeHostName(host: string): string {
  const lower = host.trim().toLowerCase();
  return lower.endsWith(':443') ? lower.slice(0, -4) : lower;
}

/** The organisation of a legacy `https://<org>.visualstudio.com` host, if `host` is one. */
export function visualStudioOrg(host: string): string | undefined {
  const h = normalizeHostName(host);
  const m = /^([a-z0-9][a-z0-9-]*)\.visualstudio\.com$/.exec(h);
  const org = m?.[1];
  if (org === undefined || reservedVsLabels.has(org) || org === 'vs-ssh') return undefined;
  return org;
}

/** Whether `host` is an Azure DevOps Services host (any spelling a remote may use). */
export function isAzureCloudHost(host: string): boolean {
  const h = normalizeHostName(host);
  return (
    h === azureHost ||
    h === 'ssh.dev.azure.com' ||
    h === 'vs-ssh.visualstudio.com' ||
    visualStudioOrg(h) !== undefined
  );
}

function decode(segment: string): string | undefined {
  try {
    return decodeURIComponent(segment);
  } catch (e: unknown) {
    if (e instanceof URIError) return undefined;
    throw e;
  }
}

function clean(path: string): readonly string[] | undefined {
  const out: string[] = [];
  for (const raw of path.split('/')) {
    if (raw === '') continue;
    const d = decode(raw);
    if (d === undefined || d === '.' || d === '..' || d.includes('/') || d.includes('\\'))
      return undefined;
    out.push(d);
  }
  return out;
}

/**
 * The repository a remote path names.
 *
 * Accepts `org/project/_git/repo`, `org/_git/repo` (project named like the repository),
 * `v3/org/project/repo` (SSH), legacy `<org>.visualstudio.com` paths with or without
 * `DefaultCollection`, and `[vdir/]collection/project/_git/repo` on Azure DevOps Server.
 */
export function parseAzureRemotePath(input: RemotePathInput): HostedRepoId | undefined {
  const segments = clean(input.path);
  if (segments === undefined || segments.length === 0) return undefined;
  const host = normalizeHostName(input.host);
  const cloud = isAzureCloudHost(host);
  const id = (h: string, org: string, project: string, name: string): HostedRepoId | undefined =>
    org === '' || project === '' || name === ''
      ? undefined
      : { host: h, owner: `${org}/${project}`, name };

  if (input.scheme === 'ssh' || segments[0] === 'v3') {
    // ssh.dev.azure.com:v3/<org>/<project>/<repo>
    if (segments[0] === 'v3' && segments.length === 4 && cloud) {
      return id(azureHost, segments[1] ?? '', segments[2] ?? '', segments[3] ?? '');
    }
    if (!segments.includes('_git')) return undefined;
  }

  const git = segments.indexOf('_git');
  if (git < 0 || segments.length !== git + 2) return undefined;
  const name = segments[git + 1] ?? '';
  const before = segments.slice(0, git);

  const vsOrg = visualStudioOrg(host);
  if (vsOrg !== undefined) {
    const rest = before[0]?.toLowerCase() === 'defaultcollection' ? before.slice(1) : before;
    if (rest.length > 1) return undefined;
    return id(azureHost, vsOrg, rest[0] ?? name, name);
  }
  if (host === azureHost || host === 'ssh.dev.azure.com') {
    if (before.length > 2 || before.length === 0) return undefined;
    return id(azureHost, before[0] ?? '', before[1] ?? name, name);
  }
  // Azure DevOps Server: the last two segments before `_git` are collection and project.
  if (before.length === 0) return undefined;
  const collection = before.length >= 2 ? (before[before.length - 2] ?? '') : (before[0] ?? '');
  const project = before.length >= 2 ? (before[before.length - 1] ?? '') : name;
  return id(host, collection, project, name);
}

/** Where a repository's REST API and web pages live. */
export interface AzureLocation {
  /** `https://dev.azure.com/<org>` or `<baseUrl>/<collection>`; no trailing slash. */
  readonly collectionUrl: string;
  readonly org: string;
  readonly project: string;
  readonly repo: string;
}

/** Splits `owner` into organisation (collection) and project; `undefined` unless exactly two parts. */
export function splitOwner(
  owner: string,
): { readonly org: string; readonly project: string } | undefined {
  const parts = owner.split('/');
  if (parts.length !== 2) return undefined;
  const [org, project] = parts;
  if (org === undefined || project === undefined || org.trim() === '' || project.trim() === '')
    return undefined;
  return { org, project };
}

/** Removes trailing slashes. */
export function trimBase(url: string): string {
  return url.replace(/\/+$/, '');
}

/** Resolves `id` against the connection's root (`baseUrl` or the SaaS default). */
export function locate(id: HostedRepoId, root: string): AzureLocation | undefined {
  const o = splitOwner(id.owner);
  if (o === undefined || id.name.trim() === '') return undefined;
  return {
    collectionUrl: `${trimBase(root)}/${encodeURIComponent(o.org)}`,
    org: o.org,
    project: o.project,
    repo: id.name,
  };
}

/** `…/<project>` base of project-scoped APIs. */
export function projectUrl(loc: Pick<AzureLocation, 'collectionUrl' | 'project'>): string {
  return `${loc.collectionUrl}/${encodeURIComponent(loc.project)}`;
}

/** `…/<project>/_apis/git/repositories/<repo>`. */
export function repoApiUrl(loc: AzureLocation): string {
  return `${projectUrl(loc)}/_apis/git/repositories/${encodeURIComponent(loc.repo)}`;
}

/** The repository's page in the browser. */
export function repoWebUrl(loc: AzureLocation): string {
  return `${projectUrl(loc)}/_git/${encodeURIComponent(loc.repo)}`;
}
