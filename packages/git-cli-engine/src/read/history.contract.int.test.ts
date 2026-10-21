/** Binds the history read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { historyContract } from './contracts/history.contract.js';

bindToGitCli(historyContract, 'history');
