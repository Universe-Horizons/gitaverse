/**
 * `ExternalToolsService`: launches the user's diff tool, merge tool, editor, terminal and file
 * manager from presets or custom command templates (F-036, F-097, F-137, F-143).
 */
import {
  type AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { EnvPort, FileSystemPort } from '@git-averse/ports';

import {
  LaunchCommandBuilder,
  type LaunchCommand,
  type LaunchContext,
} from './command-template.js';
import type { EditorDetector } from './editor-detector.js';
import { abortedError, fail, invalid } from './internal/errors.js';
import { isAbsolutePath, isBatchFile } from './internal/paths.js';
import type { ExternalLauncherPort, LaunchedTool } from './launcher.js';
import type { ToolKind } from './settings-model.js';
import type { SettingsService } from './settings-service.js';
import { defaultPresetId, findPreset, presetsFor, type ToolPreset } from './tool-presets.js';

/** Dependencies of {@link ExternalToolsService}. */
export interface ExternalToolsDeps {
  readonly settings: SettingsService;
  readonly launcher: ExternalLauncherPort;
  readonly env: EnvPort;
  readonly fs: FileSystemPort;
  /** Needed for `tools.editor = auto`. */
  readonly editors?: EditorDetector;
}

/** What a successful launch reports. */
export interface LaunchResult extends LaunchedTool {
  readonly kind: ToolKind;
  /** The preset id, or `custom`. */
  readonly preset: string;
  readonly command: LaunchCommand;
}

interface Candidate {
  readonly preset: string;
  readonly build: (ctx: LaunchContext) => Result<LaunchCommand>;
}

/** Resolves and starts external tools. */
export class ExternalToolsService {
  readonly #d: ExternalToolsDeps;

  constructor(deps: ExternalToolsDeps) {
    this.#d = deps;
  }

  /** The presets available on this platform, for one kind or all. */
  presets(kind?: ToolKind): readonly ToolPreset[] {
    const platform = this.#d.env.platform;
    const kinds: readonly ToolKind[] =
      kind === undefined ? ['diff', 'merge', 'editor', 'terminal', 'fileManager'] : [kind];
    return kinds.flatMap((k) => presetsFor(k, platform));
  }

  /**
   * The commands a launch would try, best first, without starting anything (for previews and
   * tests).
   *
   * @returns Err `Unsupported` for diff and merge with `auto` (use git's configured tool),
   * `NotFound` when `auto` finds no editor, `InvalidArgument` for an unknown preset or an
   * invalid context.
   */
  async resolve(
    kind: ToolKind,
    ctx: LaunchContext,
    o?: CallOptions,
  ): AsyncResult<readonly LaunchCommand[]> {
    const candidates = await this.#candidates(kind, ctx, o);
    if (!candidates.ok) return candidates;
    const out: LaunchCommand[] = [];
    for (const c of candidates.value) {
      const built = c.build(ctx);
      if (!built.ok) return built;
      out.push(built.value);
    }
    return ok(out);
  }

  /**
   * Starts the tool configured for `kind` (`tools.<kind>`, with the repository's override when
   * `ctx.repo` is set). Candidate programs are tried in order until one starts.
   *
   * On Windows a batch file (`.cmd`, `.bat`) is never started: it would run through `cmd.exe`,
   * which re-parses the arguments (paths could inject commands).
   *
   * @returns the launched program; Err `NotFound` when no candidate exists on this machine,
   * `Unsupported` when the only candidates were batch files, the errors of {@link resolve},
   * `Cancelled`, or the launcher's `Io` error. A launch never waits for the tool: use `exit`
   * for merge tools.
   */
  async launch(kind: ToolKind, ctx: LaunchContext, o?: CallOptions): AsyncResult<LaunchResult> {
    const candidates = await this.#candidates(kind, ctx, o);
    if (!candidates.ok) return candidates;
    let skippedBatch = false;
    for (const c of candidates.value) {
      const cancelled = abortedError(o);
      if (cancelled !== undefined) return err(cancelled);
      const built = c.build(ctx);
      if (!built.ok) return built;
      const command = built.value;
      if (this.#d.env.platform === 'win32' && isBatchFile(command.executable)) {
        skippedBatch = true;
        continue;
      }
      if (
        isAbsolutePath(this.#d.env.platform, command.executable) &&
        !(await this.#d.fs.exists(command.executable))
      ) {
        continue;
      }
      const started = this.#d.launcher.launch(
        {
          executable: command.executable,
          args: command.args,
          ...(command.cwd === undefined ? {} : { cwd: command.cwd }),
        },
        o,
      );
      if (started.ok) return ok({ ...started.value, kind, preset: c.preset, command });
      if (started.error.code !== 'NotFound') return started;
    }
    if (skippedBatch) {
      return err(
        fail(
          'Unsupported',
          'tool-batch-file',
          'The {kind} tool is a batch file (.cmd or .bat), which cannot be started safely; choose its .exe instead.',
          { kind },
        ),
      );
    }
    return err(
      fail('NotFound', 'tool-not-found', 'No program was found for the {kind} tool.', { kind }),
    );
  }

  async #candidates(
    kind: ToolKind,
    ctx: LaunchContext,
    o?: CallOptions,
  ): AsyncResult<readonly Candidate[]> {
    const selection = this.#d.settings.get(
      `tools.${kind}`,
      ctx.repo === undefined ? undefined : { repo: ctx.repo },
    );
    const fromTemplates = (preset: string, templates: readonly string[]): Candidate[] =>
      templates.map((template) => ({
        preset,
        build: (c) => new LaunchCommandBuilder().template(template).context(c).build(),
      }));

    if (selection.preset === 'custom') {
      return ok(
        fromTemplates('custom', selection.template === undefined ? [] : [selection.template]),
      );
    }
    if (selection.preset === 'auto') {
      if (kind === 'diff' || kind === 'merge') {
        return err(
          fail(
            'Unsupported',
            'tool-use-git',
            'The {kind} tool is not configured here; use the tool configured in git.',
            { kind },
          ),
        );
      }
      if (kind === 'editor') return this.#autoEditor(o);
      const id = defaultPresetId(kind);
      const preset = id === undefined ? undefined : findPreset(kind, id);
      return preset === undefined
        ? err(unknownPreset(kind, 'auto'))
        : this.#platformCandidates(preset, fromTemplates);
    }
    const preset = findPreset(kind, selection.preset);
    if (preset === undefined) return err(unknownPreset(kind, selection.preset));
    return this.#platformCandidates(preset, fromTemplates);
  }

  #platformCandidates(
    preset: ToolPreset,
    fromTemplates: (preset: string, templates: readonly string[]) => Candidate[],
  ): Result<readonly Candidate[]> {
    const templates = preset.commands[this.#d.env.platform] ?? [];
    if (templates.length === 0) {
      return err(
        fail('Unsupported', 'tool-platform', '{name} is not available on this platform.', {
          name: preset.name,
        }),
      );
    }
    return ok(fromTemplates(preset.id, templates));
  }

  async #autoEditor(o?: CallOptions): AsyncResult<readonly Candidate[]> {
    if (this.#d.editors === undefined) {
      return err(invalid('editor-detector', 'Editor detection is not available.'));
    }
    const found = await this.#d.editors.detect(o);
    if (!found.ok) return found;
    if (found.value.length === 0) {
      return err(
        fail('NotFound', 'editor-none', 'No code editor was found; choose one in the settings.'),
      );
    }
    return ok(
      found.value.map((e) => ({
        preset: e.id,
        build: (c: LaunchContext) =>
          new LaunchCommandBuilder()
            .parsed({ executable: e.executable, args: e.args })
            .context(c)
            .build(),
      })),
    );
  }
}

function unknownPreset(kind: ToolKind, preset: string): AppError {
  return invalid('tool-preset', 'There is no {kind} preset "{preset}".', {
    kind,
    preset: preset.slice(0, 50),
  });
}
