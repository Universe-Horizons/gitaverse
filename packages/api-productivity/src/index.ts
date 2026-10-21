/**
 * @git-averse/api-productivity (module M-48): the method group of the 0.6 functionality: blame
 * (F-034), the command palette's search and the author filter (F-134, F-013), settings,
 * keybindings and themes, profiles (F-141), workspaces with bulk actions, the Launchpad and the
 * WIP view (F-029, F-030, F-126, F-127), working files for the built-in editor (F-144), the
 * integrated terminal (F-145) and notifications (F-146).
 *
 * Deviations from the plan's interface sketch (`productivityMethods: (deps) => MethodGroup`),
 * kept minimal:
 *
 * 1. `productivityMethods(deps)` takes `{ services, sessions, logger? }`. `services` is a bag of
 *    the host's services (`ProductivityServices`); every member is optional and a missing one
 *    makes its methods answer `Unsupported`, so a host without a pty or without a hosting
 *    provider still serves the rest. `sessions` is the host's `RepositoryRegistry`.
 * 2. `BlamePort` lives in `git-cli-engine` (M-41), which this package may not import, so the
 *    group declares the structural `BlameApiPort` (the same signature); the real port satisfies
 *    it. `blame.file` collects the streamed hunks (file order, every line once) and cuts the list
 *    at `maxLines` (default 100 000) on a hunk boundary with `truncated: true`; `lines: false`
 *    leaves the line texts out.
 * 3. Method names are grouped by feature, not by one `productivity.` prefix: `blame.*`,
 *    `search.*`, `authors.*`, `settings.*`, `keybindings.*`, `themes.*`, `profiles.*`,
 *    `workspaces.*`, `launchpad.*`, `wip.*`, `files.*`, `terminal.*`, `notifications.*`.
 * 4. Terminal output is binary on the wire (the plan: "terminal data events as binary frames"):
 *    `terminal.data { repoId, id, data: Uint8Array, offset }` is UTF-8, `offset` counts characters
 *    produced before the chunk (the service's unit) so a client joins `terminal.replay` (bytes +
 *    `offset`) and live events without a gap. `terminal.write` takes text or bytes; bytes are
 *    decoded with one streaming decoder per terminal, so a character may span two writes. Terminal
 *    events go to the connections watching the terminal's repository; output is never logged.
 * 4b. Settings, profile, workspace and notification events go to every connection. A settings
 *    change of a repository carries `repoId` when that repository is open.
 * 5. Settings are addressed by the catalogue's dotted keys with `unknown` values (the service
 *    validates the value against the key's schema); a repository scope is a `repoId` that is
 *    mapped to the repository's path. `settings.definitions` lists defaults and scopes so a
 *    client can render a form without bundling the catalogue.
 * 6. Profiles never carry credentials (the model has account references only); the DTO returns
 *    `tabCount` instead of the saved tabs, which belong to the app-state group.
 * 7. `notifications.notify` answers whether the notification was delivered or why it was
 *    suppressed; delivery itself is the `notification.delivered` event.
 * 8. `files.write` is the `file.write` command of M-45 (undoable, one journal entry); its result
 *    omits the fingerprints and index tree that only undo uses. The request's correlation id is
 *    the operation id, so `commands.cancel` (local group) reaches it.
 * 9. Out of scope here (no feature of this module): external tools launching and editor
 *    detection (`ExternalToolsService`), commit templates, author teams. They stay available to
 *    hosts as services.
 */
export {
  bridgeEvents,
  productivityEventNames,
  productivityMethodNames,
  productivityMethods,
  type BlameApiPort,
  type ProductivityDeps,
  type ProductivityServices,
} from './methods.js';
export { productivityDto, redactedText, toBytes, fromBytes, type BlameHunkLike } from './dto.js';
export {
  defaultBlameLines,
  hasControl,
  maxBlameLines,
  maxFileTextChars,
  maxTerminalWriteBytes,
  productivitySchemas,
  repoIdParam,
  type AuthorGroupDto,
  type BlameHunkDto,
  type BlameResultDto,
  type BulkResultDto,
  type DeliveredNotificationDto,
  type FileVersionDto,
  type ItemErrorDto,
  type KeybindingResolutionDto,
  type LaunchpadItemDto,
  type LaunchpadResultDto,
  type ProductivityCoreEvents,
  type ProductivityCoreMethods,
  type ProductivityEventName,
  type ProductivityEvents,
  type ProductivityMethodName,
  type ProductivityMethods,
  type ProfileDto,
  type SearchHitDto,
  type SettingEntryDto,
  type SyncResultDto,
  type TerminalInfoDto,
  type ThemeDto,
  type WipReportDto,
  type WipRepoDto,
  type WorkingFileDto,
  type WorkspaceDto,
  type WorkspaceRepoDto,
  type WrittenFileDto,
} from './schemas.js';
