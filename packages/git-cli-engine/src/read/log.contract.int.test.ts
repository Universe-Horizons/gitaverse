/** Binds the log read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { logContract } from './contracts/log.contract.js';

bindToGitCli(logContract, 'log');
