/**
 * Git LFS basics (F-068) that need no `git lfs` invocation: whether the LFS filter is
 * configured and which root `.gitattributes` patterns route through it. (`lfs` is not in the
 * git-cli-exec subcommand allowlist; see the module comment.)
 */
import type { RepositoryInfo, Revspec } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';

import { text, type RemoteContext } from './internal/context.js';
import type { LfsStatus } from './types.js';

/** The `filter=lfs` patterns of a `.gitattributes` text (comments, macros and unset ignored). */
export function lfsPatterns(attributes: string): string[] {
  const out: string[] = [];
  for (const raw of attributes.split(/\r?\n/)) {
    const line = raw.trim();
    if (line === '' || line.startsWith('#') || line.startsWith('[attr]')) continue;
    let pattern: string;
    let rest: string;
    if (line.startsWith('"')) {
      const close = line.indexOf('"', 1);
      if (close < 0) continue;
      pattern = line.slice(1, close);
      rest = line.slice(close + 1);
    } else {
      const ws = line.search(/\s/);
      if (ws < 0) continue;
      pattern = line.slice(0, ws);
      rest = line.slice(ws);
    }
    if (rest.split(/\s+/).includes('filter=lfs')) out.push(pattern);
  }
  return out;
}

// A fixed, valid revision expression (no leading '-', no control character).
const rootAttributes = 'HEAD:.gitattributes' as Revspec;

/** See `RemotePort.lfsStatus`. */
export async function lfsStatus(
  ctx: RemoteContext,
  repo: RepositoryInfo,
  o?: CallOptions,
): AsyncResult<LfsStatus> {
  const cfg = await ctx.run(
    ctx
      .git(repo)
      .sub('config')
      .flag('-z')
      .flag('--get-regexp')
      .arg('^filter\\.lfs\\.(process|smudge)$')
      .readOnly()
      .expectExit(0, 1),
    o,
  );
  if (!cfg.ok) return cfg;
  const installed = cfg.value.exitCode === 0;
  let attributes = '';
  if (repo.worktree !== null) {
    const file = await ctx.fs.readText(ctx.path.join(repo.worktree, '.gitattributes'), o);
    if (file.ok) attributes = file.value;
    else if (file.error.code !== 'NotFound') return file;
  } else {
    const blob = await ctx.run(
      ctx.git(repo).sub('cat-file').flag('-p').rev(rootAttributes).readOnly().expectExit(0, 128),
      o,
    );
    if (!blob.ok) return blob;
    if (blob.value.exitCode === 0) attributes = text(blob.value.stdout);
  }
  const patterns = lfsPatterns(attributes);
  return ok({ installed, tracked: patterns.length > 0, patterns });
}
