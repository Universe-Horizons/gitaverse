#!/usr/bin/env node
/**
 * Entry of the `git-averse-core` developer CLI: runs the CLI on the process streams and turns
 * SIGINT / SIGTERM into a cancellation, so child git processes are killed and sinks flushed
 * before the process ends.
 */
import { formatError } from './cli/format.js';
import { runCli } from './cli/run.js';

const controller = new AbortController();
for (const sig of ['SIGINT', 'SIGTERM'] as const) {
  process.once(sig, () => {
    controller.abort();
  });
}

runCli(
  process.argv.slice(2),
  { stdout: process.stdout, stderr: process.stderr },
  { signal: controller.signal },
).then(
  (code) => {
    process.exitCode = code;
  },
  (e: unknown) => {
    // runCli never rejects; this is the redacted last resort for a defect.
    process.stderr.write(
      `${formatError({
        code: 'Internal',
        message: {
          key: 'error.host.unexpected',
          fallback: 'Unexpected failure: {error}',
          params: { error: String(e) },
        },
      })}\n`,
    );
    process.exitCode = 1;
  },
);
