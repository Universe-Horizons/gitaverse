/** In-memory `TerminalPtyPort` for tests (a copy of the application module's fake). */
import type {
  TerminalExit,
  TerminalPty,
  TerminalPtyPort,
  TerminalShellSpec,
} from '@git-averse/application';
import { AppError, err, ok, type ErrorCode, type Release, type Result } from '@git-averse/kernel';

function terminalError(code: ErrorCode, key: string, fallback: string): AppError {
  return AppError.create({ code, message: { key: `terminal.${key}`, fallback } });
}

export class FakePty implements TerminalPty {
  readonly pid: number;
  cols: number;
  rows: number;
  readonly written: string[] = [];
  readonly kills: string[] = [];
  /** When false, SIGHUP does not end the process (SIGKILL always does). */
  endsOnHup = true;
  #data = new Set<(c: string) => void>();
  #exits = new Set<(e: TerminalExit) => void>();
  #exited: TerminalExit | undefined;
  #resolve!: (e: TerminalExit) => void;
  readonly exit: Promise<TerminalExit>;

  constructor(pid: number, cols: number, rows: number) {
    this.pid = pid;
    this.cols = cols;
    this.rows = rows;
    this.exit = new Promise((r) => {
      this.#resolve = r;
    });
  }

  get hasEnded(): boolean {
    return this.#exited !== undefined;
  }

  onData(l: (c: string) => void): Release {
    this.#data.add(l);
    return { release: () => void this.#data.delete(l) };
  }

  onExit(l: (e: TerminalExit) => void): Release {
    this.#exits.add(l);
    return { release: () => void this.#exits.delete(l) };
  }

  write(data: string): Result<void> {
    if (this.#exited !== undefined) {
      return err(terminalError('PreconditionFailed', 'pty.exited', 'exited'));
    }
    this.written.push(data);
    return ok(undefined);
  }

  resize(cols: number, rows: number): Result<void> {
    if (cols > 1000 || rows > 1000) {
      return err(terminalError('InvalidArgument', 'pty.size', 'size'));
    }
    this.cols = cols;
    this.rows = rows;
    return ok(undefined);
  }

  kill(signal: 'SIGTERM' | 'SIGKILL' | 'SIGHUP' | 'SIGINT' = 'SIGTERM'): void {
    this.kills.push(signal);
    if (signal === 'SIGKILL' || this.endsOnHup) this.end({ exitCode: 0, signal: 1 });
  }

  /** Test driver: the process prints. */
  emit(chunk: string): void {
    for (const l of [...this.#data]) l(chunk);
  }

  /** Test driver: the process ends. */
  end(exit: TerminalExit = { exitCode: 0 }): void {
    if (this.#exited !== undefined) return;
    this.#exited = exit;
    for (const l of [...this.#exits]) l(exit);
    this.#resolve(exit);
  }
}

export class FakePtyPort implements TerminalPtyPort {
  readonly spawned: {
    shell: TerminalShellSpec;
    cwd: string;
    env?: Readonly<Record<string, string>>;
    pty: FakePty;
  }[] = [];
  failWith: Result<never> | undefined;
  endsOnHup = true;
  #pid = 100;

  spawn(
    shell: TerminalShellSpec,
    options: { cwd: string; env?: Readonly<Record<string, string>>; cols?: number; rows?: number },
  ): Result<FakePty> {
    if (this.failWith !== undefined) return this.failWith;
    const pty = new FakePty(++this.#pid, options.cols ?? 80, options.rows ?? 24);
    pty.endsOnHup = this.endsOnHup;
    this.spawned.push({
      shell,
      cwd: options.cwd,
      ...(options.env === undefined ? {} : { env: options.env }),
      pty,
    });
    return ok(pty);
  }

  get last(): FakePty {
    const l = this.spawned[this.spawned.length - 1];
    if (l === undefined) throw new Error('nothing spawned');
    return l.pty;
  }
}
