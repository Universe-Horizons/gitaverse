/** The shared HostingProviderPort contract against the in-process simulator (github.com and GHES). */
import { ghesSim, githubComSim } from './__fixtures__/github-server.js';
import { SimHttp } from './__fixtures__/harness.js';
import { githubSubject } from './__fixtures__/subject.js';
import { hostingProviderContract } from './hosting-provider.contract.js';

hostingProviderContract('github.com (simulator)', () =>
  githubSubject(githubComSim(), (sim) => Promise.resolve({ http: new SimHttp(sim) }), {
    host: 'github.com',
  }),
);

hostingProviderContract('GitHub Enterprise Server (simulator)', () =>
  githubSubject(ghesSim(), (sim) => Promise.resolve({ http: new SimHttp(sim) }), {
    host: 'ghe.example.com',
  }),
);
