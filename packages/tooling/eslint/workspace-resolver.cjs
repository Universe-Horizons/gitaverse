'use strict';
/**
 * Minimal eslint-module-utils (legacy, interfaceVersion 2) resolver used by
 * eslint-plugin-boundaries. It resolves:
 * - `@git-averse/<pkg>[/<subpath>]` to the TypeScript source named by the package's
 *   `exports[...]["@git-averse/source"]` condition (source consumption, no build needed);
 * - relative imports with the NodeNext `.js` extension to the `.ts` source file;
 * - node built-ins to `null` (core modules), and other bare specifiers through Node.
 */
const fs = require('node:fs');
const { builtinModules } = require('node:module');
const path = require('node:path');

const repoRoot = path.resolve(__dirname, '../../..');
const packagesDir = path.join(repoRoot, 'packages');
const sourceCondition = '@git-averse/source';

/** @type {Map<string, string> | undefined} */
let workspaceMap;

function getWorkspaceMap() {
  if (workspaceMap !== undefined) return workspaceMap;
  workspaceMap = new Map();
  for (const dir of fs.readdirSync(packagesDir)) {
    const pkgJsonPath = path.join(packagesDir, dir, 'package.json');
    if (!fs.existsSync(pkgJsonPath)) continue;
    const pkg = JSON.parse(fs.readFileSync(pkgJsonPath, 'utf8'));
    for (const [subpath, conditions] of Object.entries(pkg.exports ?? {})) {
      const target = conditions && conditions[sourceCondition];
      if (typeof target !== 'string') continue;
      const specifier = subpath === '.' ? pkg.name : `${pkg.name}/${subpath.slice(2)}`;
      workspaceMap.set(specifier, path.resolve(packagesDir, dir, target));
    }
  }
  return workspaceMap;
}

function isFile(p) {
  try {
    return fs.statSync(p).isFile();
  } catch {
    return false;
  }
}

function resolveFile(base) {
  const candidates = [base];
  if (/\.[cm]?js$/.test(base)) candidates.push(base.replace(/\.([cm]?)js$/, '.$1ts'));
  candidates.push(`${base}.ts`, path.join(base, 'index.ts'));
  return candidates.find(isFile);
}

exports.interfaceVersion = 2;

exports.resolve = function resolve(source, file) {
  const bare = source.startsWith('node:') ? source.slice(5) : source;
  if (source.startsWith('node:') || builtinModules.includes(bare))
    return { found: true, path: null };
  const ws = getWorkspaceMap().get(source);
  if (ws !== undefined) return { found: true, path: ws };
  if (source.startsWith('.') || path.isAbsolute(source)) {
    const resolved = resolveFile(path.resolve(path.dirname(file), source));
    return resolved === undefined ? { found: false } : { found: true, path: resolved };
  }
  try {
    return { found: true, path: require.resolve(source, { paths: [path.dirname(file)] }) };
  } catch {
    return { found: false };
  }
};
