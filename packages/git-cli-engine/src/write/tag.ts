/** `TagCli`: lightweight, annotated and signed tags (F-057, F-061 via create with `force`). */
import type { Ref, RefName, RepositoryInfo } from '@git-averse/domain';
import { err, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { TagCreateOptions, TagPort } from '@git-averse/ports';

import {
  invalidArgument,
  recode,
  shortName,
  type Refinement,
  type WriteContext,
} from './internal/context.js';

const tagRules: readonly Refinement[] = [
  {
    id: 'tagNotFound',
    pattern: /^error: tag '[^']*' not found/m,
    code: 'NotFound',
    fallback: 'The tag does not exist.',
  },
];

/** Git CLI implementation of {@link TagPort}. */
export class TagCli implements TagPort {
  readonly #ctx: WriteContext;

  constructor(ctx: WriteContext) {
    this.#ctx = ctx;
  }

  /**
   * `git tag [-f] [-a|-s|--no-sign] [-F -] <name> [<target>]`; the message goes through stdin.
   * A signed tag without a message gets an empty one (signing needs an annotated tag).
   */
  async create(repo: RepositoryInfo, opts: TagCreateOptions, o?: CallOptions): AsyncResult<Ref> {
    const name = shortName(opts.name, 'refs/tags/');
    if (!name.ok) return name;
    if (opts.message?.includes('\0') === true) {
      return err(invalidArgument('tagMessageNul', 'A tag message must not contain NUL.'));
    }
    let b = this.#ctx.git(repo).sub('tag');
    if (opts.force === true) b = b.flag('-f');
    const annotated = opts.message !== undefined || opts.sign === true;
    if (opts.sign === true) b = b.flag('-s');
    else if (annotated) b = b.flag('-a');
    if (opts.sign === false) b = b.flag('--no-sign');
    // `git tag` strips `#` lines by default even with -F; keep the message as given (like
    // `git commit -F`, which only trims whitespace).
    if (annotated)
      b = b
        .flag('--cleanup=whitespace')
        .opt('-F', '-')
        .stdin(opts.message ?? '');
    b = b.arg(name.value);
    if (opts.target !== undefined) b = b.rev(opts.target);
    const r = await this.#ctx.run(b, o, tagRules);
    if (!r.ok) {
      if (r.error.details['reason'] === 'signingFailed') {
        return err(recode(r.error, 'AuthFailed', 'signingFailed', 'Signing the tag failed.'));
      }
      return r;
    }
    return this.#ctx.readRef(repo, opts.name, o);
  }

  /** `git tag -d <name>`. */
  async delete(repo: RepositoryInfo, name: RefName, o?: CallOptions): AsyncResult<void> {
    const short = shortName(name, 'refs/tags/');
    if (!short.ok) return short;
    return this.#ctx.exec(this.#ctx.git(repo).sub('tag').flag('-d').arg(short.value), o, tagRules);
  }
}
