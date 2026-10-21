/**
 * Spawn cost per OS (feeds `ProcessScheduler` defaults in git-cli-exec): time from `spawn` to
 * exit of a trivial child, and the same with stdout drained.
 */
import { dirname } from 'node:path';

import { bench, describe } from 'vitest';

import { NodeProcessSpawner } from './node-process-spawner.js';

const spawner = new NodeProcessSpawner();
const env = { PATH: dirname(process.execPath) };

async function drain(stream: AsyncIterable<Uint8Array>): Promise<void> {
  const iterator = stream[Symbol.asyncIterator]();
  while (!(await iterator.next()).done) {
    // discard
  }
}

describe(`spawn cost (${process.platform})`, () => {
  bench('spawn + exit (node -e "")', async () => {
    const r = spawner.spawn({
      executable: process.execPath,
      args: ['-e', ''],
      env,
      stdin: 'ignore',
    });
    if (!r.ok) throw new Error(r.error.message.fallback);
    await Promise.all([drain(r.value.stdout), drain(r.value.stderr), r.value.exit]);
  });

  bench('spawn + 1 MiB stdout', async () => {
    const r = spawner.spawn({
      executable: process.execPath,
      args: ['-e', 'process.stdout.write(Buffer.alloc(1 << 20))'],
      env,
      stdin: 'ignore',
    });
    if (!r.ok) throw new Error(r.error.message.fallback);
    await Promise.all([drain(r.value.stdout), drain(r.value.stderr), r.value.exit]);
  });
});
