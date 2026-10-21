/** Binds the refs read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { refsContract } from './contracts/refs.contract.js';

bindToGitCli(refsContract, 'refs');
