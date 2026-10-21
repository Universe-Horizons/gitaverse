/**
 * Command templates for external tools (diff/merge tool, editor, terminal, file manager).
 *
 * A template is a command line such as `code --wait --diff "{local}" "{remote}"`. It is split
 * into arguments once (quotes group words, no shell is ever involved) and the placeholders are
 * substituted afterwards, one argument at a time, so a value can never add, remove or split
 * arguments. A {@link LaunchCommandBuilder} turns a template and a context into a spawn spec.
 */
import { err, ok, type Result } from '@git-averse/kernel';

import { hasControlChars, invalid } from './internal/errors.js';

/** The placeholders a template may use. */
export const templatePlaceholders = [
  'file',
  'repo',
  'line',
  'local',
  'remote',
  'base',
  'merged',
] as const;
export type TemplatePlaceholder = (typeof templatePlaceholders)[number];

/** Values for placeholders; `line` is a positive integer. */
export interface LaunchContext {
  readonly file?: string;
  readonly repo?: string;
  readonly line?: number;
  readonly local?: string;
  readonly remote?: string;
  readonly base?: string;
  readonly merged?: string;
}

/** Maximum template length and argument count. */
export const MAX_TEMPLATE_LENGTH = 2000;
export const MAX_TEMPLATE_ARGS = 64;

/** A parsed template: the literal executable and the argument templates. */
export interface ParsedTemplate {
  readonly executable: string;
  readonly args: readonly string[];
}

const placeholderPattern = /\{([a-z]+)\}/g;

/**
 * Splits `template` into words. Double and single quotes group; inside double quotes `\"` and
 * `\\` are escapes (other backslashes stay literal, so Windows paths work). Outside quotes
 * backslashes are literal.
 *
 * @returns Err `InvalidArgument` for an unterminated quote, an empty template, control
 * characters, an unknown placeholder, or a placeholder in the executable.
 */
export function parseCommandTemplate(template: string): Result<ParsedTemplate> {
  if (template.length > MAX_TEMPLATE_LENGTH) {
    return err(invalid('template', 'The command template is too long.'));
  }
  if (hasControlChars(template.replace(/[\t\n\r]/g, ' '))) {
    return err(invalid('template', 'The command template contains control characters.'));
  }
  const words: string[] = [];
  let current = '';
  let inWord = false;
  let quote: '"' | "'" | undefined;
  for (let i = 0; i < template.length; i++) {
    const ch = template[i] ?? '';
    if (quote === undefined) {
      if (ch === '"' || ch === "'") {
        quote = ch;
        inWord = true;
      } else if (ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r') {
        if (inWord) words.push(current);
        current = '';
        inWord = false;
      } else {
        current += ch;
        inWord = true;
      }
    } else if (ch === quote) {
      quote = undefined;
    } else if (
      quote === '"' &&
      ch === '\\' &&
      (template[i + 1] === '"' || template[i + 1] === '\\')
    ) {
      current += template[i + 1] ?? '';
      i++;
    } else {
      current += ch;
    }
  }
  if (quote !== undefined)
    return err(invalid('template', 'The command template has an unterminated quote.'));
  if (inWord) words.push(current);
  const [executable, ...args] = words;
  if (executable === undefined || executable === '') {
    return err(invalid('template', 'The command template is empty.'));
  }
  if (args.length > MAX_TEMPLATE_ARGS) {
    return err(invalid('template', 'The command template has too many arguments.'));
  }
  if (/[{}]/.test(executable)) {
    return err(
      invalid('template-executable', 'The program of a command template must be literal.'),
    );
  }
  for (const word of args) {
    for (const m of word.matchAll(placeholderPattern)) {
      const name = m[1] ?? '';
      // Widening the literal tuple to string[] only to test membership.
      if (!(templatePlaceholders as readonly string[]).includes(name)) {
        return err(invalid('template-placeholder', 'Unknown placeholder {name}.', { name }));
      }
    }
    const stripped = word.replace(placeholderPattern, '');
    if (/[{}]/.test(stripped)) {
      return err(invalid('template-placeholder', 'Unbalanced braces in the command template.'));
    }
  }
  return ok({ executable, args });
}

/** What to spawn. */
export interface LaunchCommand {
  readonly executable: string;
  readonly args: readonly string[];
  readonly cwd?: string;
}

function valueOf(ctx: LaunchContext, name: TemplatePlaceholder): Result<string | undefined> {
  if (name === 'line') {
    const line = ctx.line ?? 1;
    if (!Number.isInteger(line) || line < 1 || line > 100_000_000) {
      return err(invalid('launch-context', 'The line number is not valid.'));
    }
    return ok(String(line));
  }
  const v = ctx[name];
  if (v === undefined) return ok(undefined);
  if (v === '' || v.includes('\u0000') || /[\r\n]/.test(v)) {
    return err(invalid('launch-context', 'The value of {name} is not a valid path.', { name }));
  }
  return ok(v);
}

/**
 * Builder of a {@link LaunchCommand} (Builder pattern): `new LaunchCommandBuilder().template(t)
 * .context(ctx).build()`.
 *
 * Safety: the executable is literal; every substituted value is a single argument; a value at
 * the start of an argument (`{file}`, `{file}:{line}`) that would make it start with `-` is
 * refused (it could be read as an option), as are values with NUL or line breaks.
 */
export class LaunchCommandBuilder {
  #template: ParsedTemplate | undefined;
  #context: LaunchContext = {};
  #templateError: Result<never> | undefined;

  /** Sets the template text. */
  template(text: string): this {
    const parsed = parseCommandTemplate(text);
    if (parsed.ok) {
      this.#template = parsed.value;
      this.#templateError = undefined;
    } else {
      this.#template = undefined;
      this.#templateError = parsed;
    }
    return this;
  }

  /** Sets an already parsed template. */
  parsed(template: ParsedTemplate): this {
    this.#template = template;
    this.#templateError = undefined;
    return this;
  }

  /** Sets (replaces) the placeholder values. */
  context(ctx: LaunchContext): this {
    this.#context = ctx;
    return this;
  }

  /** The placeholders the template uses. */
  usedPlaceholders(): readonly TemplatePlaceholder[] {
    const used = new Set<TemplatePlaceholder>();
    for (const word of this.#template?.args ?? []) {
      for (const m of word.matchAll(placeholderPattern)) {
        const name = m[1] as TemplatePlaceholder; // validated by parseCommandTemplate
        used.add(name);
      }
    }
    return [...used];
  }

  /**
   * @returns Err `InvalidArgument` when no valid template was set, a used placeholder has no
   * value, or a value is unsafe. The working directory is `ctx.repo` when given.
   */
  build(): Result<LaunchCommand> {
    if (this.#templateError !== undefined) return this.#templateError;
    const template = this.#template;
    if (template === undefined) return err(invalid('template', 'No command template was set.'));
    const args: string[] = [];
    for (const word of template.args) {
      let failure: Result<never> | undefined;
      // A value at the start of the word decides whether the argument looks like an option.
      const leadingPlaceholder = /^\{[a-z]+\}/.test(word);
      const substituted = word.replace(placeholderPattern, (_all, raw: string) => {
        const name = raw as TemplatePlaceholder; // validated by parseCommandTemplate
        const v = valueOf(this.#context, name);
        if (!v.ok) {
          failure ??= v;
          return '';
        }
        if (v.value === undefined) {
          failure ??= err(
            invalid('launch-context', 'The value of {name} is required by the command.', { name }),
          );
          return '';
        }
        return v.value;
      });
      if (failure !== undefined) return failure;
      if (leadingPlaceholder && substituted.startsWith('-')) {
        return err(invalid('launch-context', 'A path must not start with "-".'));
      }
      args.push(substituted);
    }
    const repo = this.#context.repo;
    return ok({
      executable: template.executable,
      args,
      ...(repo === undefined ? {} : { cwd: repo }),
    });
  }
}
