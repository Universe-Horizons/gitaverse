import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import {
  isAzureCloudHost,
  locate,
  normalizeHostName,
  parseAzureRemotePath,
  projectUrl,
  repoApiUrl,
  repoWebUrl,
  splitOwner,
  visualStudioOrg,
} from './remote-path.js';

const parse = (host: string, path: string, scheme: 'https' | 'http' | 'ssh' | 'git' = 'https') =>
  parseAzureRemotePath({ host, path, scheme });

describe('host recognition', () => {
  it.each([
    ['dev.azure.com', true],
    ['DEV.AZURE.COM', true],
    ['dev.azure.com:443', true],
    ['ssh.dev.azure.com', true],
    ['vs-ssh.visualstudio.com', true],
    ['contoso.visualstudio.com', true],
    ['code.visualstudio.com', false],
    ['marketplace.visualstudio.com', false],
    ['visualstudio.com', false],
    ['github.com', false],
    ['tfs.example.com', false],
    ['evil-dev.azure.com', false],
    ['dev.azure.com.evil.test', false],
  ])('isAzureCloudHost(%s) = %s', (host, expected) => {
    expect(isAzureCloudHost(host)).toBe(expected);
  });

  it('extracts the organisation of legacy hosts only', () => {
    expect(visualStudioOrg('contoso.visualstudio.com')).toBe('contoso');
    expect(visualStudioOrg('vs-ssh.visualstudio.com')).toBeUndefined();
    expect(visualStudioOrg('dev.azure.com')).toBeUndefined();
  });

  it('normalises case and the default port', () => {
    expect(normalizeHostName(' Dev.Azure.Com:443 ')).toBe('dev.azure.com');
    expect(normalizeHostName('tfs:8080')).toBe('tfs:8080');
  });
});

describe('parseAzureRemotePath', () => {
  it('parses the HTTPS layout', () => {
    expect(parse('dev.azure.com', 'acme/Web/_git/app')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Web',
      name: 'app',
    });
  });

  it('uses the repository name as project when the project segment is omitted', () => {
    expect(parse('dev.azure.com', 'acme/_git/app')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/app',
      name: 'app',
    });
  });

  it('decodes percent-encoded project and repository names', () => {
    expect(parse('dev.azure.com', 'acme/My%20Project/_git/my%20repo')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/My Project',
      name: 'my repo',
    });
  });

  it('parses the SSH layout and normalises its host', () => {
    expect(parse('ssh.dev.azure.com', 'v3/acme/Web/app', 'ssh')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Web',
      name: 'app',
    });
    expect(parse('vs-ssh.visualstudio.com', 'v3/acme/Web/app', 'ssh')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Web',
      name: 'app',
    });
  });

  it('parses legacy visualstudio.com remotes with and without DefaultCollection', () => {
    expect(parse('acme.visualstudio.com', 'Web/_git/app')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Web',
      name: 'app',
    });
    expect(parse('acme.visualstudio.com', 'DefaultCollection/Web/_git/app')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/Web',
      name: 'app',
    });
    expect(parse('acme.visualstudio.com', '_git/app')).toEqual({
      host: 'dev.azure.com',
      owner: 'acme/app',
      name: 'app',
    });
  });

  it('parses Azure DevOps Server layouts with a virtual directory', () => {
    expect(parse('tfs.example.com', 'tfs/DefaultCollection/Web/_git/app')).toEqual({
      host: 'tfs.example.com',
      owner: 'DefaultCollection/Web',
      name: 'app',
    });
    expect(parse('tfs.example.com:8080', 'DefaultCollection/Web/_git/app', 'http')).toEqual({
      host: 'tfs.example.com:8080',
      owner: 'DefaultCollection/Web',
      name: 'app',
    });
    expect(parse('tfs.example.com', 'DefaultCollection/_git/app')).toEqual({
      host: 'tfs.example.com',
      owner: 'DefaultCollection/app',
      name: 'app',
    });
  });

  it.each([
    ['dev.azure.com', ''],
    ['dev.azure.com', 'acme'],
    ['dev.azure.com', 'acme/Web'],
    ['dev.azure.com', 'acme/Web/_git'],
    ['dev.azure.com', 'acme/Web/_git/app/extra'],
    ['dev.azure.com', '_git/app'],
    ['dev.azure.com', 'a/b/c/_git/app'],
    ['dev.azure.com', 'acme/%E0%A4%A/_git/app'],
    ['dev.azure.com', 'acme/../_git/app'],
    ['dev.azure.com', 'acme/a%2Fb/_git/app'],
    ['tfs.example.com', '_git/app'],
    ['tfs.example.com', 'owner/repo'],
  ])('rejects %s %j', (host, path) => {
    expect(parse(host, path)).toBeUndefined();
  });

  it('rejects an SSH path of the wrong shape', () => {
    expect(parse('ssh.dev.azure.com', 'v3/acme/Web', 'ssh')).toBeUndefined();
    expect(parse('ssh.dev.azure.com', 'v3/acme/Web/app/extra', 'ssh')).toBeUndefined();
    expect(parse('github.com', 'v3/acme/Web/app', 'ssh')).toBeUndefined();
  });

  it('round-trips generated names through the HTTPS layout (property)', () => {
    const name = fc.stringMatching(/^[A-Za-z0-9][A-Za-z0-9 _.-]{0,20}[A-Za-z0-9]$/);
    fc.assert(
      fc.property(name, name, name, (org, proj, repo) => {
        const path = [org, proj, '_git', repo].map(encodeURIComponent).join('/');
        expect(parse('dev.azure.com', path)).toEqual({
          host: 'dev.azure.com',
          owner: `${org}/${proj}`,
          name: repo,
        });
        const ssh = ['v3', org, proj, repo].map(encodeURIComponent).join('/');
        expect(parse('ssh.dev.azure.com', ssh, 'ssh')).toEqual({
          host: 'dev.azure.com',
          owner: `${org}/${proj}`,
          name: repo,
        });
      }),
    );
  });

  it('never throws on arbitrary paths (property)', () => {
    fc.assert(
      fc.property(
        fc.string(),
        fc.constantFrom('dev.azure.com', 'tfs.example.com', 'a.visualstudio.com'),
        (path, host) => {
          parse(host, path);
        },
      ),
    );
  });
});

describe('locations and URLs', () => {
  it('splits owners into exactly organisation and project', () => {
    expect(splitOwner('acme/Web')).toEqual({ org: 'acme', project: 'Web' });
    for (const bad of ['acme', 'a/b/c', '', '/Web', 'acme/', ' /x'])
      expect(splitOwner(bad)).toBeUndefined();
  });

  it('builds API and web URLs with encoded segments', () => {
    const loc = locate(
      { host: 'dev.azure.com', owner: 'my org/My Project', name: 'my repo' },
      'https://dev.azure.com/',
    );
    expect(loc).toBeDefined();
    if (loc === undefined) return;
    expect(projectUrl(loc)).toBe('https://dev.azure.com/my%20org/My%20Project');
    expect(repoApiUrl(loc)).toBe(
      'https://dev.azure.com/my%20org/My%20Project/_apis/git/repositories/my%20repo',
    );
    expect(repoWebUrl(loc)).toBe('https://dev.azure.com/my%20org/My%20Project/_git/my%20repo');
  });

  it('puts the virtual directory of a server in front of the collection', () => {
    const loc = locate(
      { host: 'tfs.example.com', owner: 'DefaultCollection/Web', name: 'app' },
      'https://tfs.example.com/tfs',
    );
    expect(loc?.collectionUrl).toBe('https://tfs.example.com/tfs/DefaultCollection');
  });

  it('refuses owners that are not organisation/project', () => {
    expect(
      locate({ host: 'dev.azure.com', owner: 'acme', name: 'app' }, 'https://dev.azure.com'),
    ).toBeUndefined();
    expect(
      locate({ host: 'dev.azure.com', owner: 'acme/Web', name: ' ' }, 'https://dev.azure.com'),
    ).toBeUndefined();
  });
});
