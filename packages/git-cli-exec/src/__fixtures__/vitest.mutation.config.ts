/**
 * Vitest configuration for mutation testing of git-cli-exec (`command/`, `errors/`): only the
 * unit project (no real git), resolved relative to this file so Stryker's sandbox copy is used.
 *
 * Used by a Stryker run whose `vitest.configFile` points here (git-cli-exec is not in the root
 * stryker.config.json scope; see the module notes in src/index.ts).
 */
import { defineConfig } from 'vitest/config';

import { packageProjects } from '../../../../vitest.shared.js';

const [unit] = packageProjects('git-cli-exec');

// eslint-disable-next-line import-x/no-default-export -- Vitest loads the default export.
export default defineConfig({ ...unit, test: { ...unit?.test, name: 'exec-mutation' } });
