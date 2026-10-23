// Bundles the main process (ESM) and the preload (CommonJS, required by the sandbox) with
// esbuild. Workspace packages are bundled from their TypeScript sources; third-party packages
// (native addons included) stay external and load from node_modules.
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { build } from 'esbuild';

const here = dirname(fileURLToPath(import.meta.url));

/** Keeps every bare import external except the workspace's own packages. */
const externals = {
  name: 'externals',
  setup(b) {
    b.onResolve({ filter: /^[^./]/ }, (args) =>
      args.path.startsWith('@git-averse/') ? undefined : { path: args.path, external: true },
    );
  },
};

const common = {
  bundle: true,
  platform: 'node',
  target: 'node22',
  sourcemap: true,
  conditions: ['@git-averse/source'],
  plugins: [externals],
  logLevel: 'warning',
};

await Promise.all([
  build({
    ...common,
    entryPoints: [join(here, 'main.ts')],
    outfile: join(here, '../dist-electron/main.js'),
    format: 'esm',
  }),
  build({
    ...common,
    entryPoints: [join(here, 'preload.ts')],
    outfile: join(here, '../dist-electron/preload.cjs'),
    format: 'cjs',
  }),
]);
