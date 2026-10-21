/**
 * The seam between the scenario DSL and the command pipeline (M-18).
 *
 * `application/commands` does not exist when this module is built, and `application-testing`
 * must not depend on the pipeline's concrete types. The DSL therefore talks to a
 * `CommandRunner`; M-18 supplies one (`executor.run`, `journal.undo`, `journal.redo` bound to the
 * session) through `scenario().withCommands(...)` or `createTestSession({ commands })`. Until
 * then every command answers `Err(Unsupported)`.
 */
import { AppError, err, type AsyncResult, type CallOptions } from '@git-averse/kernel';

/** Structural shape of a command request (`{ type, params }`); M-18's `CommandSpec` fits it. */
export interface CommandSpec {
  readonly type: string;
  readonly params: unknown;
}

/** Opaque command outcome; M-18's `CommandResult` fits it. */
export type CommandResult = object;

/** Runs commands against one session. */
export interface CommandRunner {
  run(spec: CommandSpec, o?: CallOptions): AsyncResult<CommandResult>;
  undo(o?: CallOptions): AsyncResult<CommandResult>;
  redo(o?: CallOptions): AsyncResult<CommandResult>;
}

function unsupported(what: string): AppError {
  return AppError.create({
    code: 'Unsupported',
    message: {
      key: 'testing.commands.notInstalled',
      fallback: `No command runner is installed in this test session (${what}).`,
    },
  });
}

/** The runner of a session without a command pipeline: every call is `Err(Unsupported)`. */
export const noCommandRunner: CommandRunner = {
  run: (spec) => Promise.resolve(err(unsupported(`run ${spec.type}`))),
  undo: () => Promise.resolve(err(unsupported('undo'))),
  redo: () => Promise.resolve(err(unsupported('redo'))),
};
