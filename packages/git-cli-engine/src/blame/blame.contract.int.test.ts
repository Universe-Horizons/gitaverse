/** Binds the blame contract to the CLI blame port over real git (every scenario). */
import { bindBlameContract } from './__fixtures__/int.js';
import { blameContract } from './contracts/blame.contract.js';

bindBlameContract(blameContract, 'git-cli (cached)', {});
bindBlameContract(blameContract, 'git-cli (uncached)', { cacheMaxBytes: 0 });
