/**
 * @git-averse/api-local (module M-24): the method group for the 0.2 functionality: commands
 * (`commands.run/list/cancel`), the undo journal (`undo.*`), and one family of convenience
 * methods per service (`staging.*`, `commit.*`, `branch.*`, `tag.*`, `stash.*`, `history.*`,
 * `worktree.*`, `submodule.*`, `ignore.*`, `init.*`, `hooks.*`, `signing.*`), plus the events
 * `op.started`, `op.output`, `op.progress`, `op.finished` and `journal.changed`. Features F-028,
 * F-040 to F-051, F-053, F-055 to F-067.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-24), kept minimal:
 *
 * 1. `localMethods` also takes `sessions: Pick<RepositoryRegistry, 'get'>`: the sketched
 *    dependencies have no way to resolve a `repoId` to a `RepositorySession`, which every
 *    repository method needs. Hosts pass the registry they already give the read group.
 * 2. `localSchemas.methods` and `localSchemas.events` are keyed by method and event name with
 *    `{ params, result }` / payload zod schemas; `localSchemas.commands` is keyed by
 *    `CommandKind`. The wire schemas validate shapes, limits and cheap syntax only (no defaults,
 *    no transforms); the command handlers apply defaults and validate semantics themselves.
 * 3. `localDto` has more mappers than the four of the sketch (message, warning, stash, ...);
 *    `journalEntry`, `commandResult`, `hookInfo` and `signingStatus` are all there.
 * 4. A command's operation id is the request's correlation id (so `commands.cancel` can name
 *    it before `op.started` arrives); undo and redo get pipeline-generated ids (steps are
 *    `queued-only`: not cancellable once running).
 * 5. Events are scoped to the repository of the operation: clients receive them after
 *    `repos.open` (which subscribes the connection), like `repo.changed`.
 * 6. Convenience methods that wrap services accept native and absolute paths (the services
 *    convert them); `commands.run` takes repository-relative paths like the pipeline. Host
 *    paths (`init.create`, `worktree.*`) must be absolute: nothing resolves against the core
 *    process's working directory. `staging.restore` and `commit.amendMessage` expose the
 *    service's fixed options only.
 * 7. Names: `hooks.setPath` runs `hooks.setHooksPath`; `signing.signers.list/add/remove` are the
 *    allowed signers file.
 */
export { localMethods, localMethodNames, localEventNames, type LocalDeps } from './methods.js';
export { localDto } from './dto.js';
export { commandKindMethods } from './method-names.js';
export {
  localSchemas,
  commandSpecParam,
  commandResultSchema,
  journalEntrySchema,
  type AllowedSignerDto,
  type CommandResultDto,
  type GpgKeyDto,
  type HookInfoDto,
  type HooksViewDto,
  type JournalEntryDto,
  type CoreEvents,
  type CoreMethods,
  type LocalEventName,
  type LocalEvents,
  type LocalMethodName,
  type LocalMethods,
  type SignatureStatusDto,
  type SigningStatusDto,
  type SshKeyDto,
  type StashEntryDto,
  type SubmoduleDto,
  type WarningDto,
  type WorktreeDto,
} from './schemas.js';
