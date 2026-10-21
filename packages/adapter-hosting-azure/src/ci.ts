/** CI status and pull request templates of the Azure DevOps provider. */
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { notFound, type AzureApi } from './api.js';
import type {
  HostedCiCheck,
  HostedCiStatus,
  HostedPrTemplate,
  HostedRepoId,
  HostingProviderPort,
} from './hosting-types.js';
import { asObject, objects, str } from './json.js';
import { buildCiStatus, mapBuild, mapCommitStatus, valueObjects } from './mappers.js';
import { repoApiUrl, repoWebUrl } from './remote-path.js';

/** Template files probed in the default branch (case as Azure documents them). */
export const templatePaths: readonly string[] = [
  '/.azuredevops/pull_request_template.md',
  '/.vsts/pull_request_template.md',
  '/.github/pull_request_template.md',
  '/docs/pull_request_template.md',
  '/pull_request_template.md',
];
/** Folder of named templates. */
export const templateFolder = '/.azuredevops/pull_request_template';
const maxTemplates = 20;
const maxTemplateBytes = 256 * 1024;
const fullSha = /^[0-9a-f]{40}$/i;
const builds = 100;

/** Implements `ciStatus` and `templates`. */
export function ciApi(api: AzureApi): Pick<HostingProviderPort, 'ciStatus' | 'templates'> {
  const ciStatus = (
    repo: HostedRepoId,
    ref: string,
    o?: CallOptions,
  ): AsyncResult<HostedCiStatus> =>
    api.scope(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      let sha = ref;
      if (!fullSha.test(ref)) {
        // A bare name is a branch first, then a tag; `refs/...` names are used as they are.
        const candidates = ref.startsWith('refs/')
          ? [ref]
          : [`refs/heads/${ref}`, `refs/tags/${ref}`];
        let oid: string | undefined;
        for (const full of candidates) {
          // `filter` is a prefix match (`heads/main` also lists `heads/main-2`), so page through.
          const refs = await api.values(
            {
              method: 'GET',
              url: `${repoApiUrl(loc.value)}/refs`,
              query: { filter: full.slice('refs/'.length), $top: 1000 },
            },
            c,
          );
          if (!refs.ok) return refs;
          oid = str(
            refs.value.find((r) => str(r, 'name') === full),
            'objectId',
          );
          if (oid !== undefined) break;
        }
        if (oid === undefined) return err(notFound(`the ref ${ref}`));
        sha = oid;
      }
      sha = sha.toLowerCase();
      const statuses = await api.object(
        {
          method: 'GET',
          url: `${repoApiUrl(loc.value)}/commits/${encodeURIComponent(sha)}/statuses`,
          query: { latestOnly: true },
        },
        c,
      );
      if (!statuses.ok) return statuses;
      const checks: HostedCiCheck[] = [];
      const seen = new Set<string>();
      for (const s of valueObjects(statuses.value)) {
        const check = mapCommitStatus(s);
        // Newest first: the first entry per context is the current one.
        if (check === undefined || seen.has(check.name)) continue;
        seen.add(check.name);
        checks.push(check);
      }
      // Builds are a best-effort addition: a token without build scope still gets statuses.
      const repoJson = await api.object({ method: 'GET', url: repoApiUrl(loc.value) }, c);
      const repoId = repoJson.ok ? str(repoJson.value, 'id') : undefined;
      if (repoId !== undefined) {
        const b = await api.object(
          {
            method: 'GET',
            url: `${loc.value.collectionUrl}/${encodeURIComponent(loc.value.project)}/_apis/build/builds`,
            query: {
              repositoryId: repoId,
              repositoryType: 'TfsGit',
              queryOrder: 'queueTimeDescending',
              $top: builds,
            },
          },
          c,
        );
        if (b.ok) {
          const latest = new Set<string>();
          for (const j of valueObjects(b.value)) {
            if (str(j, 'sourceVersion')?.toLowerCase() !== sha) continue;
            const check = mapBuild(j);
            if (check === undefined || latest.has(check.name)) continue;
            latest.add(check.name);
            checks.push(check);
          }
        } else if (b.error.code === 'Cancelled' || b.error.code === 'Timeout') {
          return b;
        } else {
          api.ctx.logger.debug('azure.ci.builds.skipped', { code: b.error.code });
        }
      }
      return ok(buildCiStatus(sha, checks, `${repoWebUrl(loc.value)}/commit/${sha}`));
    });

  const templates = (
    repo: HostedRepoId,
    o?: CallOptions,
  ): AsyncResult<readonly HostedPrTemplate[]> =>
    api.scope(o, async (c) => {
      const loc = api.loc(repo);
      if (!loc.ok) return loc;
      const read = async (path: string): AsyncResult<string | undefined> => {
        const r = await api.send(
          {
            method: 'GET',
            url: `${repoApiUrl(loc.value)}/items`,
            query: { path, $format: 'text', includeContent: true },
            accept: 'text/plain',
            maxResponseBytes: maxTemplateBytes,
            acceptStatuses: [404],
          },
          c,
        );
        if (!r.ok) {
          // An oversized template is skipped, not fatal.
          return r.error.code === 'Io' && r.error.details['maxResponseBytes'] !== undefined
            ? ok(undefined)
            : r;
        }
        return ok(r.value.status === 404 ? undefined : r.value.text());
      };
      const out: HostedPrTemplate[] = [];
      for (const path of templatePaths) {
        const body = await read(path);
        if (!body.ok) return body;
        if (body.value !== undefined) {
          out.push({ name: out.length === 0 ? 'default' : path.slice(1), body: body.value });
          if (out.length === 1) break; // The first location found wins as the default.
        }
      }
      const folder = await api.send(
        {
          method: 'GET',
          url: `${repoApiUrl(loc.value)}/items`,
          query: { scopePath: templateFolder, recursionLevel: 'oneLevel' },
          acceptStatuses: [404],
        },
        c,
      );
      if (!folder.ok) return folder;
      if (folder.value.status !== 404) {
        const json = folder.value.json();
        const entries = objects(asObject(json), 'value');
        const files = entries
          .filter((e) => e['isFolder'] !== true)
          .map((e) => str(e, 'path'))
          .filter((p): p is string => p !== undefined && /\.md$/i.test(p))
          .sort((a, b) => a.localeCompare(b));
        for (const path of files) {
          if (out.length >= maxTemplates) break;
          const body = await read(path);
          if (!body.ok) return body;
          if (body.value === undefined) continue;
          const name = path.slice(path.lastIndexOf('/') + 1);
          out.push({
            name:
              name.toLowerCase() === 'default.md' && !out.some((t) => t.name === 'default')
                ? 'default'
                : name,
            body: body.value,
          });
        }
      }
      // `default` first, then by name.
      out.sort((a, b) =>
        a.name === 'default' ? -1 : b.name === 'default' ? 1 : a.name.localeCompare(b.name),
      );
      return ok(out);
    });

  return { ciStatus, templates };
}
