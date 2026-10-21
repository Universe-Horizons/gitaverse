/** Binds the status read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { statusContract } from './contracts/status.contract.js';

bindToGitCli(statusContract, 'status');
