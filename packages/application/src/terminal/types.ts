/** Types of the terminal module: the pty surface it needs, ids, info records and events. */
import type { RepoId, RepoPath } from '@git-averse/domain';
import type { Brand, Release, Result } from '@git-averse/kernel';

/** Identifies one terminal session; unique within a service. */
export type TerminalId = Brand<string, 'TerminalId'>;

/** The program started inside the pty (structurally the same as adapter-pty's `ShellSpec`). */
export interface TerminalShellSpec {
  readonly executable: string;
  readonly args?: readonly string[];
}

/** How the pty process ended. */
export interface TerminalExit {
  readonly exitCode: number;
  readonly signal?: number;
}

/** A running pseudo-terminal (structurally a subset of adapter-pty's `PtyHandle`). */
export interface TerminalPty {
  readonly pid: number;
  readonly cols: number;
  readonly rows: number;
  onData(listener: (chunk: string) => void): Release;
  onExit(listener: (exit: TerminalExit) => void): Release;
  readonly exit: Promise<TerminalExit>;
  write(data: string): Result<void>;
  resize(cols: number, rows: number): Result<void>;
  kill(signal?: 'SIGTERM' | 'SIGKILL' | 'SIGHUP' | 'SIGINT'): void;
}

/**
 * Starts pseudo-terminals. Structurally identical to adapter-pty's `PtyPort`, redeclared here
 * because the application layer must not import an adapter (see index.ts, deviation 1).
 */
export interface TerminalPtyPort {
  spawn(
    shell: TerminalShellSpec,
    options: {
      readonly cwd: string;
      readonly env?: Readonly<Record<string, string>>;
      readonly cols?: number;
      readonly rows?: number;
    },
  ): Result<TerminalPty>;
}

/** `running` until the process ends; an exited terminal stays listed until it is closed. */
export type TerminalState = 'running' | 'exited';

/** Public description of one terminal. */
export interface TerminalInfo {
  readonly id: TerminalId;
  readonly repoId: RepoId;
  /** The worktree the terminal was opened for (its starting directory). */
  readonly worktree: RepoPath;
  /** Last working directory the shell reported (OSC 7 / OSC 9;9); the worktree until then. */
  readonly cwd: string;
  readonly state: TerminalState;
  readonly exit?: TerminalExit;
  readonly cols: number;
  readonly rows: number;
  readonly pid: number;
  /** Characters currently held for replay. */
  readonly bufferedChars: number;
}

/** Why a terminal was closed. */
export type TerminalCloseReason = 'requested' | 'sessionClosed' | 'serviceDisposed';

/** Events of {@link TerminalService.events}. */
export interface TerminalEventMap {
  'terminal.opened': { readonly info: TerminalInfo };
  /** Output; `offset` is the number of characters produced before this chunk. */
  'terminal.data': { readonly id: TerminalId; readonly data: string; readonly offset: number };
  'terminal.cwd': { readonly id: TerminalId; readonly cwd: string };
  'terminal.resized': { readonly id: TerminalId; readonly cols: number; readonly rows: number };
  'terminal.exited': { readonly id: TerminalId; readonly exit: TerminalExit };
  'terminal.closed': { readonly id: TerminalId; readonly reason: TerminalCloseReason };
}

/** Options of {@link TerminalService.open}. */
export interface OpenTerminalOptions {
  /**
   * Starting directory: the session's worktree (default) or another worktree of the same
   * repository (when the service has `listWorktrees`).
   */
  readonly worktree?: string;
  readonly cols?: number;
  readonly rows?: number;
  /** Extra environment variables for the shell. */
  readonly env?: Readonly<Record<string, string>>;
  readonly signal?: AbortSignal;
}

/** What {@link TerminalService.attach} returns. */
export interface TerminalAttachment {
  /** Output produced before attaching (up to the buffer cap), in order. */
  readonly replay: string;
  /** True when older output was dropped to respect the cap. */
  readonly truncated: boolean;
  /** Characters produced before the first chunk the listener will get. */
  readonly offset: number;
  release(): void;
}

/** Filter of {@link TerminalService.list}. */
export interface TerminalFilter {
  readonly repoId?: RepoId;
  readonly worktree?: string;
}
