/**
 * Re-records golden corpora (`*.golden.test.ts`) with a specific git binary.
 *
 * Usage: npm run golden:record -- [--git /usr/bin/git] [vitest filters...]
 * Sets GOLDEN_RECORD=1 and GIT_AVERSE_TEST_GIT, then runs the golden tests of every unit project.
 */
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '../../..');
const args = process.argv.slice(2);
const gitIdx = args.indexOf('--git');
const gitBinary = gitIdx >= 0 ? args[gitIdx + 1] : undefined;
const rest = gitIdx >= 0 ? args.filter((_, i) => i !== gitIdx && i !== gitIdx + 1) : args;

const vitestBin = createRequire(import.meta.url).resolve('vitest/vitest.mjs');
const env: NodeJS.ProcessEnv = { ...process.env, GOLDEN_RECORD: '1' };
if (gitBinary !== undefined) env['GIT_AVERSE_TEST_GIT'] = gitBinary;

const child = spawn(
  process.execPath,
  [vitestBin, 'run', '--project', '!*:int', '.golden.test.', ...rest],
  { cwd: repoRoot, env, stdio: 'inherit' },
);
child.on('exit', (code) => {
  process.exitCode = code ?? 1;
});
