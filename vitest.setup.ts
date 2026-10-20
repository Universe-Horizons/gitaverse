/**
 * Global Vitest setup: makes fast-check runs reproducible and tunable from the environment.
 * - FC_SEED=<int>      replay a failing property run (the seed is printed on failure)
 * - FC_NUM_RUNS=<int>  raise the number of runs (nightly); default stays at fast-check's 100
 */
import { configureGlobal } from 'fast-check';

function intFromEnv(name: string): number | undefined {
  const raw = process.env[name];
  if (raw === undefined || raw.trim() === '') return undefined;
  const value = Number.parseInt(raw, 10);
  if (!Number.isSafeInteger(value)) throw new Error(`${name} must be an integer, got "${raw}"`);
  return value;
}

const seed = intFromEnv('FC_SEED');
const numRuns = intFromEnv('FC_NUM_RUNS');

configureGlobal({
  ...(seed === undefined ? {} : { seed }),
  ...(numRuns === undefined ? {} : { numRuns }),
});
