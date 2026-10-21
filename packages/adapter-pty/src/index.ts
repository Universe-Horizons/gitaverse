/**
 * M-46 `adapter-pty`: `PtyPort` over node-pty (native, N-API; ConPTY on Windows).
 *
 * Deviations from the plan sketch (`spawn(shell, { cwd; env; cols; rows }): Result<PtyHandle>`):
 * 1. `PtyPort`, `PtyHandle`, `ShellSpec`, `PtySpawnOptions` and `PtyExit` are declared in this
 *    package: `@git-averse/ports` (not owned here) has no PtyPort. Hosts and the terminal service
 *    (M-47) need them in `ports`; they are plain structural interfaces and can move unchanged.
 * 2. `spawn` takes a trailing `o?: CallOptions` (coding-standards §6); aborting its signal kills
 *    the process. `env` holds extra variables only: the shell inherits an allowlist of the host
 *    environment (no tokens or credentials), never the whole of it.
 * 3. `NodePty` takes an `EnvPort` (shell selection, inherited variables) and optional test seams.
 * 4. node-pty is loaded lazily; a missing native build yields Err `Unsupported`, not a crash.
 */
export { NodePty, loadNodePty, MAX_PTY_SIZE, DEFAULT_COLS, DEFAULT_ROWS } from './node-pty.js';
export type { NodePtyOptions, PtyBackend, PtyBackendProcess } from './node-pty.js';
export type { PtyExit, PtyHandle, PtyPort, PtySpawnOptions, ShellSpec } from './pty-port.js';
export { selectShell } from './shell.js';
export { buildPtyEnv, isAllowedInherited } from './pty-env.js';
