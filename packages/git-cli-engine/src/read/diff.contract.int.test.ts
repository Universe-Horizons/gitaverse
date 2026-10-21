/** Binds the diff read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { diffContract } from './contracts/diff.contract.js';

bindToGitCli(diffContract, 'diff');
