/**
 * Shared provider contract against recorded payloads served through undici's MockAgent, for a
 * github.com connection and a GitHub Enterprise Server connection with an explicit base URL.
 */
import { ghesSim, githubComSim } from './__fixtures__/github-server.js';
import { githubSubject } from './__fixtures__/subject.js';
import { mountSimulator } from './__fixtures__/undici-http.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

hostingProviderContract('github.com (undici MockAgent)', () =>
  githubSubject(
    githubComSim(),
    (sim) => Promise.resolve(mountSimulator([{ origin: 'https://api.github.com', sim }])),
    { host: 'github.com' },
  ),
);

hostingProviderContract('GHES with baseUrl (undici MockAgent)', () =>
  githubSubject(
    ghesSim(),
    (sim) => Promise.resolve(mountSimulator([{ origin: 'https://ghe.example.com', sim }])),
    { host: 'ghe.example.com', baseUrl: 'https://ghe.example.com' },
  ),
);

hostingProviderContract('GHES under a sub-path with /api/v3 baseUrl (undici MockAgent)', () =>
  githubSubject(
    ghesSim(),
    (sim) => Promise.resolve(mountSimulator([{ origin: 'https://ghe.example.com', sim }])),
    { host: 'ghe.example.com', baseUrl: 'https://ghe.example.com/api/v3/' },
  ),
);
