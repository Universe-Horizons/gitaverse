/**
 * Type-checks the package that contains a directory and reports only the diagnostics located in
 * that directory, so a module owner is not blocked by work in progress in sibling modules.
 *
 * Usage: npm run typecheck:dir -- packages/domain/src/graph
 * Exit code 1 when the directory has errors; diagnostics elsewhere are summarised as a count.
 */
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '../../..');
const target = process.argv[2];
if (target === undefined) {
  console.error('usage: npm run typecheck:dir -- packages/<pkg>/src/<module>');
  process.exit(2);
}
const rel = relative(repoRoot, resolve(process.cwd(), target)).split(sep).join('/');
const match = /^packages\/([^/]+)(\/|$)/.exec(rel);
if (match === null) {
  console.error(`not inside packages/: ${rel}`);
  process.exit(2);
}
const pkgDir = `packages/${match[1] ?? ''}`;
const tsconfig = join(repoRoot, pkgDir, 'tsconfig.test.json');
if (!existsSync(tsconfig)) {
  console.error(`missing ${tsconfig}`);
  process.exit(2);
}
const tscBin = createRequire(import.meta.url).resolve('typescript/bin/tsc');
const result = spawnSync(process.execPath, [tscBin, '-p', tsconfig, '--pretty', 'false'], {
  cwd: repoRoot,
  encoding: 'utf8',
});
const output = `${result.stdout}${result.stderr}`;
const prefix = rel.endsWith('/') ? rel : `${rel}/`;
const errorLine = /^(.+?)\(\d+,\d+\): error TS\d+/;
const mine: string[] = [];
let others = 0;
let current: string[] | undefined;
for (const line of output.split(/\r?\n/)) {
  const m = errorLine.exec(line);
  if (m !== null) {
    const file = (m[1] ?? '').split(sep).join('/');
    if (file.startsWith(prefix) || file === rel) {
      current = mine;
      mine.push(line);
    } else {
      current = undefined;
      others++;
    }
  } else if (current !== undefined && line.startsWith(' ')) {
    current.push(line);
  }
}
for (const line of mine) console.log(line);
console.log(
  `typecheck:dir ${rel}: ${String(mine.filter((l) => errorLine.test(l)).length)} error(s) here, ${String(others)} elsewhere in the program`,
);
process.exitCode = mine.length > 0 ? 1 : 0;
