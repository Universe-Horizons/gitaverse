/** Binds the graph read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { graphContract } from './contracts/graph.contract.js';

bindToGitCli(graphContract, 'graph');
