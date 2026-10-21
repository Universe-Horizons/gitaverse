/** Binds the config read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { configContract } from './contracts/config.contract.js';

bindToGitCli(configContract, 'config');
