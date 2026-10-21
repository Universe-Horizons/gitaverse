/**
 * Terminal service (module M-47): `TerminalService`, the backend of the integrated terminal
 * (feature F-145): a registry of pseudo-terminal sessions per worktree over a pty port, with
 * lifecycle events, bounded output replay for late subscribers and working-directory tracking.
 *
 * Deviations from the plan's interface sketch
 * (`open(session, { worktree }): AsyncResult<TerminalId>; write; resize; close; events`):
 *
 * 1. The pty surface is declared here (`TerminalPtyPort`, `TerminalPty`, `TerminalShellSpec`,
 *    `TerminalExit`) because `@git-averse/ports` has no `PtyPort` and the application layer may
 *    not import adapter-pty (L4). The shapes are structural subsets of adapter-pty's `PtyPort`,
 *    so `NodePty` is assignable without an adapter. When `PtyPort` moves to `ports`, these
 *    aliases can be replaced one for one.
 * 2. `open`'s `worktree` is optional (default: the session's worktree). A different worktree is
 *    accepted only when the service has `listWorktrees` and the path is in its answer, so a
 *    caller cannot start a shell in an arbitrary directory through this API.
 * 3. The shell is a service dependency (`shell`), chosen by the host; there is no per-open
 *    shell override. The service takes a `TimerSource` for the close grace period.
 * 4. Additions: `attach` (replay + live listener without gap), `get`, `list`, `closeSession`,
 *    `watchRegistry` (closes a repository's terminals on the registry's `repo.closed`, which
 *    fires for `registry.close` and for a direct `session.dispose()` alike), `dispose`. `write`
 *    and `resize` are synchronous (`Result`).
 * 5. An exited terminal stays registered (its output remains replayable) until `close`.
 * 6. Output is delivered unmodified; the replay buffer is capped in UTF-16 code units
 *    (default 1 Mi) and drops the oldest output. Output is never logged.
 */
export { TerminalService, terminalDefaults, type TerminalServiceDeps } from './service.js';
export { OutputBuffer } from './buffer.js';
export { CwdTracker, parseCwdPayload, maxCwdLength } from './cwd.js';
export type {
  OpenTerminalOptions,
  TerminalAttachment,
  TerminalCloseReason,
  TerminalEventMap,
  TerminalExit,
  TerminalFilter,
  TerminalId,
  TerminalInfo,
  TerminalPty,
  TerminalPtyPort,
  TerminalShellSpec,
  TerminalState,
} from './types.js';
