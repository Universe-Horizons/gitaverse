/** Binds the blob read contract to the CLI read engine over real git (every scenario). */
import { bindToGitCli } from './__fixtures__/contract-binding.js';
import { blobContract } from './contracts/blob.contract.js';

bindToGitCli(blobContract, 'blob');
