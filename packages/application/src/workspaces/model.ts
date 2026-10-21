/**
 * Persisted workspace model: zod schemas are the source of truth for the stored document; the
 * public view types (`Workspace`, `WorkspaceRepo`) are what the services return.
 */
import { z } from 'zod';

/** Schema version written by this build. */
export const WORKSPACES_SCHEMA_VERSION = 1;
/** Store document name. */
export const workspacesDocumentName = 'workspaces/workspaces';

/** Most workspaces, repository records and repositories per workspace. */
export const MAX_WORKSPACES = 500;
export const MAX_REPOS = 10_000;
export const MAX_REPOS_PER_WORKSPACE = 5000;
export const MAX_NAME_LENGTH = 128;

/** How a workspace's membership is defined. */
export const workspaceKinds = ['manual', 'folder', 'codeWorkspace'] as const;
export type WorkspaceKind = (typeof workspaceKinds)[number];

const idSchema = z
  .string()
  .min(1)
  .max(96)
  .regex(/^[a-z0-9][a-z0-9._-]*$/);
const pathSchema = z.string().min(1).max(4096);
const timestampSchema = z.number().int().nonnegative();

/** `#rrggbb`. */
export const colorSchema = z.string().regex(/^#[0-9a-fA-F]{6}$/);

/** One known repository (shared by every workspace that lists it). */
export const repoRecordSchema = z
  .object({
    id: idSchema,
    path: pathSchema,
    alias: z.string().min(1).max(MAX_NAME_LENGTH).optional(),
    favourite: z.boolean(),
    addedAt: timestampSchema,
  })
  .strict();
export type RepoRecord = z.infer<typeof repoRecordSchema>;

/** A stored workspace. */
export const workspaceRecordSchema = z
  .object({
    id: idSchema,
    name: z.string().min(1).max(MAX_NAME_LENGTH),
    kind: z.enum(workspaceKinds),
    /** The synced folder or `.code-workspace` file. */
    source: pathSchema.optional(),
    color: colorSchema.optional(),
    hidden: z.boolean(),
    favourite: z.boolean(),
    order: z.number().int().nonnegative(),
    repoIds: z.array(idSchema).max(MAX_REPOS_PER_WORKSPACE),
    /** Paths removed by hand from a synced workspace; a sync does not bring them back. */
    excluded: z.array(pathSchema).max(MAX_REPOS_PER_WORKSPACE),
    createdAt: timestampSchema,
    syncedAt: timestampSchema.optional(),
  })
  .strict();
export type WorkspaceRecord = z.infer<typeof workspaceRecordSchema>;

/** The stored document. */
export const workspacesDocumentSchema = z
  .object({
    schemaVersion: z.literal(WORKSPACES_SCHEMA_VERSION),
    repos: z.array(repoRecordSchema).max(MAX_REPOS),
    workspaces: z.array(workspaceRecordSchema).max(MAX_WORKSPACES),
  })
  .strict()
  .superRefine((doc, ctx) => {
    const repoIds = new Set<string>();
    for (const r of doc.repos) {
      if (repoIds.has(r.id)) ctx.addIssue({ code: 'custom', message: `duplicate repo id ${r.id}` });
      repoIds.add(r.id);
    }
    const wsIds = new Set<string>();
    for (const w of doc.workspaces) {
      if (wsIds.has(w.id))
        ctx.addIssue({ code: 'custom', message: `duplicate workspace id ${w.id}` });
      wsIds.add(w.id);
      if (new Set(w.repoIds).size !== w.repoIds.length) {
        ctx.addIssue({ code: 'custom', message: `workspace ${w.id} lists a repository twice` });
      }
      for (const id of w.repoIds) {
        if (!repoIds.has(id)) {
          ctx.addIssue({ code: 'custom', message: `workspace ${w.id} lists unknown repo ${id}` });
        }
      }
    }
  });
export type WorkspacesDocument = z.infer<typeof workspacesDocumentSchema>;

/** The empty document. */
export const emptyDocument = (): WorkspacesDocument => ({
  schemaVersion: WORKSPACES_SCHEMA_VERSION,
  repos: [],
  workspaces: [],
});

/** A repository of a workspace as returned by the services. */
export interface WorkspaceRepo {
  readonly id: string;
  readonly path: string;
  readonly alias?: string;
  /** The alias, else the folder name. */
  readonly name: string;
  readonly favourite: boolean;
  /** Only set when the listing checked the file system (`list({ checkMissing: true })`). */
  readonly missing?: boolean;
}

/** A workspace with its repositories, in stored order. */
export interface Workspace {
  readonly id: string;
  readonly name: string;
  readonly kind: WorkspaceKind;
  readonly source?: string;
  readonly color?: string;
  readonly hidden: boolean;
  readonly favourite: boolean;
  readonly order: number;
  readonly repos: readonly WorkspaceRepo[];
  /** Repositories removed by hand from a synced workspace. */
  readonly excluded: readonly string[];
  readonly createdAt: number;
  readonly syncedAt?: number;
}

/** `slug` made unique among `taken` with a numeric suffix (`app`, `app-2`, ...). */
export function uniqueId(base: string, fallback: string, taken: ReadonlySet<string>): string {
  const slug =
    base
      .toLowerCase()
      .normalize('NFKD')
      .replace(/\p{M}+/gu, '')
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '')
      .slice(0, 48) || fallback;
  let id = slug;
  for (let i = 2; taken.has(id); i++) id = `${slug}-${String(i)}`;
  return id;
}
