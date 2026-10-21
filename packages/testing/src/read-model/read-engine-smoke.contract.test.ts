import { InMemoryReadModel } from './in-memory-read-model.js';
import { readEngineSmokeContract } from './read-engine-smoke.contract.js';
import { scenarioBuilder } from './scenario-builder.js';

/** The `basic` git-fixtures recipe, as scenario data. */
function basic(): ReturnType<ReturnType<typeof scenarioBuilder>['build']> {
  return scenarioBuilder()
    .commit('a', { files: { 'README.md': 'hello\n', 'src/index.ts': 'export {};\n' } })
    .commit('b', { files: { 'README.md': 'hello world\n' } })
    .commit('c', { files: { 'docs/guide.md': '# Guide\n' } })
    .branch('feature', { at: 'b' })
    .build();
}

readEngineSmokeContract.bind({
  label: 'in-memory, scenarioBuilder',
  make: (scenario) => {
    if (scenario !== 'basic') throw new Error(`scenario ${scenario} is not modelled here`);
    const data = basic();
    return Promise.resolve({ port: new InMemoryReadModel(data), info: data.repo, repo: data });
  },
});
