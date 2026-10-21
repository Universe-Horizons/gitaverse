/**
 * Names of the scenario catalogue of `@git-averse/git-fixtures`. Duplicated because this package
 * may not import git-fixtures; a type test (`scenario-names.type.test.ts`) keeps both equal.
 */
export const contractScenarioNames = [
  'basic',
  'tracked-branch',
  'detached',
  'bare',
  'shallow',
  'worktrees',
  'submodules',
  'sha256',
  'unicode-paths',
  'crlf',
  'conflict',
  'octopus',
  'orphan',
  'large-tags',
  'hooks-reject',
  'index-locked',
  'dirty-tree',
  'binary',
  'renames',
  'empty',
] as const;

/** A scenario a contract suite asks a binding for. */
export type ContractScenarioName = (typeof contractScenarioNames)[number];
