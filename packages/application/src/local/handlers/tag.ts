/**
 * Tag commands (F-057, F-061): create (lightweight or annotated), delete, rename and move. Undo is the
 * pipeline's default: every tag ref goes back to its old object (compare-and-swap). Renaming or
 * moving an annotated tag creates a new tag object with the same message (the old object is what
 * undo restores).
 */
import { z } from 'zod';

import { parseOid, parseRefName, type Oid, type Ref, type RefName } from '@git-averse/domain';
import { ok, type AsyncResult } from '@git-averse/kernel';

import type { CommandContext, CommandHandler } from '../../commands/index.js';
import {
  findRef,
  localFail,
  message,
  messageSchema,
  must,
  opts,
  refNameSchema,
  resolveCommit,
  rev,
  revSchema,
  tagRef,
} from '../internal/support.js';
import type { TagCreateParams, TagMoveParams, TagRenameParams, TagResult } from '../types.js';

import type { LocalHandler } from './handler.js';

const tagName = refNameSchema(tagRef);

/** Tags never touch the worktree, so they may change during a merge or rebase. */
const anyOperation = true;

async function existingTag(ctx: CommandContext, ref: RefName): AsyncResult<Ref> {
  const found = await findRef(ctx, ref);
  if (!found.ok) return found;
  if (found.value === undefined)
    return localFail('NotFound', 'tag.missing', 'No such tag.', { name: ref });
  return ok(found.value);
}

async function absentTag(ctx: CommandContext, ref: RefName): AsyncResult<void> {
  const found = await findRef(ctx, ref);
  if (!found.ok) return found;
  if (found.value !== undefined) {
    return localFail('PreconditionFailed', 'tag.exists', 'A tag with this name exists.', {
      name: ref,
    });
  }
  return ok(undefined);
}

/** Every tag by full name (one `for-each-ref` for any number of names). */
async function allTags(ctx: CommandContext): AsyncResult<Map<string, Ref>> {
  const listed = await ctx.engine.refs.list(
    ctx.session.info,
    { patterns: ['refs/tags/'] },
    opts(ctx),
  );
  if (!listed.ok) return listed;
  return ok(new Map(listed.value.map((r) => [r.name, r])));
}

/**
 * Rollback of a bulk delete that failed part-way: re-creates the tags this run deleted (newest
 * first), each only where the name is still free. Best effort and without the signal, so it
 * runs to the end; the original failure is what the caller reports.
 */
async function restoreTags(ctx: CommandContext, deleted: readonly TagResult[]): Promise<void> {
  for (const d of [...deleted].reverse()) {
    const ref = parseRefName(d.ref);
    const oid = parseOid(d.oid);
    if (!ref.ok || !oid.ok) continue;
    await ctx.engine.refUpdate.update(
      ctx.session.info,
      ref.value,
      oid.value,
      null,
      'git-averse: rollback tag.delete',
      {},
    );
  }
}

/** The annotation message of an annotated tag (`null` for a lightweight one). */
async function annotationOf(ctx: CommandContext, tag: Ref): AsyncResult<string | null> {
  if (tag.objectType !== 'tag') return ok(null);
  const enriched = await ctx.engine.refs.enrich(
    ctx.session.info,
    [tag.name],
    ['annotation'],
    opts(ctx),
  );
  if (!enriched.ok) return enriched;
  const a = enriched.value.find((r) => r.name === tag.name)?.annotation ?? tag.annotation;
  if (a === undefined) return ok(tag.name.slice('refs/tags/'.length));
  const body = a.body.replace(/\s+$/, '');
  return ok(body === '' ? a.subject : `${a.subject}\n\n${body}`);
}

/** The commit a tag finally points at. */
function targetOf(tag: Ref): Oid {
  return tag.peeled ?? tag.oid;
}

/**
 * Points `ref` at `target`: a new annotated tag object when `annotation` is set, the commit
 * itself otherwise (compare-and-swap against `expected`).
 */
async function writeTag(
  ctx: CommandContext,
  ref: RefName,
  target: Oid,
  annotation: string | null,
  expected: Oid | null,
  reason: string,
): AsyncResult<Oid> {
  const repo = ctx.session.info;
  if (annotation !== null) {
    const created = await ctx.engine.tag.create(
      repo,
      { name: ref, target: rev(target), message: annotation, force: expected !== null },
      opts(ctx),
    );
    return created.ok ? ok(created.value.oid) : created;
  }
  const r = await ctx.engine.refUpdate.update(repo, ref, target, expected, reason, opts(ctx));
  return r.ok ? ok(target) : r;
}

const createSchema = z.object({
  name: tagName,
  target: revSchema.optional(),
  message: messageSchema.optional(),
  sign: z.boolean().optional(),
  force: z.boolean().default(false),
});

/** `tag.create`. */
export const tagCreateHandler: LocalHandler<'tag.create'> = {
  type: 'tag.create',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: createSchema,
  describe: (p: TagCreateParams) =>
    message('tag.create.describe', `Create tag ${p.name}`, { name: p.name }),
  touches: () => ['refs'],
  refsTouched: (p) => [must(tagRef(p.name))],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    if (p.force) return ok([]);
    const r = await absentTag(ctx, must(tagRef(p.name)));
    return r.ok ? ok([]) : r;
  },
  async execute(ctx, p) {
    const ref = must(tagRef(p.name));
    const r = await ctx.engine.tag.create(
      ctx.session.info,
      {
        name: ref,
        ...(p.target === undefined ? {} : { target: rev(p.target) }),
        ...(p.message === undefined ? {} : { message: p.message }),
        ...(p.sign === undefined ? {} : { sign: p.sign }),
        force: p.force,
      },
      opts(ctx),
    );
    return r.ok ? ok({ ref, oid: r.value.oid }) : r;
  },
};

const deleteSchema = z.object({ names: z.array(tagName).min(1).max(10_000) });

/** `tag.delete` (several at once). */
export const tagDeleteHandler: LocalHandler<'tag.delete'> = {
  type: 'tag.delete',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: deleteSchema,
  describe: (p) =>
    p.names.length === 1
      ? message('tag.delete.describe', `Delete tag ${p.names[0] ?? ''}`, { name: p.names[0] ?? '' })
      : message('tag.delete.describeMany', `Delete ${String(p.names.length)} tags`, {
          count: p.names.length,
        }),
  touches: () => ['refs'],
  refsTouched: (p) => [...new Set(p.names.map((n) => must(tagRef(n))))],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const tags = await allTags(ctx);
    if (!tags.ok) return tags;
    for (const n of p.names) {
      const ref = must(tagRef(n));
      if (!tags.value.has(ref)) {
        return localFail('NotFound', 'tag.missing', 'No such tag.', { name: ref });
      }
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const tags = await allTags(ctx);
    if (!tags.ok) return tags;
    const deleted: TagResult[] = [];
    for (const ref of new Set(p.names.map((n) => must(tagRef(n))))) {
      const tag = tags.value.get(ref);
      if (tag === undefined) {
        await restoreTags(ctx, deleted);
        return localFail('NotFound', 'tag.missing', 'No such tag.', { name: ref });
      }
      const r = await ctx.engine.tag.delete(ctx.session.info, ref, opts(ctx));
      if (!r.ok) {
        // A failed command is not journaled: put back what this run already deleted.
        await restoreTags(ctx, deleted);
        return r;
      }
      deleted.push({ ref, oid: tag.oid });
    }
    return ok({ deleted });
  },
};

const renameSchema = z.object({ from: tagName, to: tagName });

/** `tag.rename`: created under the new name at the same commit, then the old name deleted. */
export const tagRenameHandler: LocalHandler<'tag.rename'> = {
  type: 'tag.rename',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: renameSchema,
  describe: (p: TagRenameParams) =>
    message('tag.rename.describe', `Rename tag ${p.from} to ${p.to}`, { from: p.from, to: p.to }),
  touches: () => ['refs'],
  refsTouched: (p) => [must(tagRef(p.from)), must(tagRef(p.to))],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const from = must(tagRef(p.from));
    const to = must(tagRef(p.to));
    if (from === to)
      return localFail('InvalidArgument', 'tag.renameSame', 'The new name is the old name.');
    const a = await existingTag(ctx, from);
    if (!a.ok) return a;
    const b = await absentTag(ctx, to);
    return b.ok ? ok([]) : b;
  },
  async execute(ctx, p) {
    const from = must(tagRef(p.from));
    const to = must(tagRef(p.to));
    const tag = await existingTag(ctx, from);
    if (!tag.ok) return tag;
    const annotation = await annotationOf(ctx, tag.value);
    if (!annotation.ok) return annotation;
    const created = await writeTag(
      ctx,
      to,
      targetOf(tag.value),
      annotation.value,
      null,
      'git-averse: tag.rename',
    );
    if (!created.ok) return created;
    const removed = await ctx.engine.refUpdate.delete(
      ctx.session.info,
      from,
      tag.value.oid,
      opts(ctx),
    );
    if (!removed.ok) {
      // Not journaled: drop the copy so the failed rename leaves no second tag behind
      // (best effort and without the signal, like every rollback).
      await ctx.engine.refUpdate.delete(ctx.session.info, to, created.value, {});
      return removed;
    }
    return ok({ ref: to, oid: created.value });
  },
};

const moveSchema = z.object({ name: tagName, target: revSchema });

/** `tag.move`: points the tag at another commit (annotations are kept). */
export const tagMoveHandler: LocalHandler<'tag.move'> = {
  type: 'tag.move',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: moveSchema,
  describe: (p: TagMoveParams) =>
    message('tag.move.describe', `Move tag ${p.name} to ${p.target}`, {
      name: p.name,
      target: p.target,
    }),
  touches: () => ['refs'],
  refsTouched: (p) => [must(tagRef(p.name))],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const t = await existingTag(ctx, must(tagRef(p.name)));
    if (!t.ok) return t;
    const target = await resolveCommit(ctx, p.target);
    return target.ok ? ok([]) : target;
  },
  async execute(ctx, p) {
    const ref = must(tagRef(p.name));
    const tag = await existingTag(ctx, ref);
    if (!tag.ok) return tag;
    const target = await resolveCommit(ctx, p.target);
    if (!target.ok) return target;
    const annotation = await annotationOf(ctx, tag.value);
    if (!annotation.ok) return annotation;
    const previous = must(parseOid(tag.value.oid));
    const moved = await writeTag(
      ctx,
      ref,
      target.value,
      annotation.value,
      previous,
      'git-averse: tag.move',
    );
    if (!moved.ok) return moved;
    return ok({ ref, oid: moved.value, previous });
  },
};

/** The tag handlers. */
export const tagHandlers: readonly CommandHandler[] = [
  tagCreateHandler,
  tagDeleteHandler,
  tagRenameHandler,
  tagMoveHandler,
];
