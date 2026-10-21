/** Pathspec matching for the in-memory read model (the `Pathspec` subset of gitglossary(7)). */
import type { Pathspec } from '@git-averse/ports';

function globToRegExp(glob: string, icase: boolean): RegExp {
  let re = '';
  for (let i = 0; i < glob.length; i++) {
    const c = glob.charAt(i);
    if (c === '*') {
      if (glob.charAt(i + 1) === '*') {
        re += '.*';
        i++;
        if (glob.charAt(i + 1) === '/') i++;
      } else {
        re += '[^/]*';
      }
    } else if (c === '?') {
      re += '[^/]';
    } else {
      re += c.replace(/[.+^${}()|[\]\\]/g, '\\$&');
    }
  }
  return new RegExp(`^${re}(/.*)?$`, icase ? 'i' : '');
}

function matchesOne(spec: Pathspec, path: string): boolean {
  const icase = spec.magic === 'icase';
  const p = icase ? path.toLowerCase() : path;
  const s = (icase ? spec.path.toLowerCase() : spec.path).replace(/\/+$/, '');
  if (s === '.' || s === '') return true;
  if (spec.magic === 'glob') return globToRegExp(s, false).test(p);
  return p === s || p.startsWith(`${s}/`);
}

/**
 * A predicate over repository-relative paths: true when any non-exclude spec matches and no
 * `exclude` spec does. No specs (or only excludes) select every path not excluded. Without
 * magic a spec is literal: it selects the path itself and everything below it.
 */
export function pathspecMatcher(specs: readonly Pathspec[] | undefined): (path: string) => boolean {
  if (specs === undefined || specs.length === 0) return () => true;
  const include = specs.filter((s) => s.magic !== 'exclude');
  const exclude = specs.filter((s) => s.magic === 'exclude');
  return (path) =>
    (include.length === 0 || include.some((s) => matchesOne(s, path))) &&
    !exclude.some((s) => matchesOne({ path: s.path }, path));
}
