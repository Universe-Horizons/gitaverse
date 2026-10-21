/** Binds the discovery read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { discoveryContract } from './contracts/discovery.contract.js';

bindToGitCli(discoveryContract, 'discovery');
