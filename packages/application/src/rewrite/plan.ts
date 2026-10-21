/**
 * `RebasePlan` (Builder, F-088): an immutable interactive-rebase plan — pick, reword, edit,
 * squash, fixup, drop, exec, break, `--rebase-merges` items and reordering — with a
 * CLI-compatible todo text (`toTodo` / `fromTodo`).
 *
 * The todo text is what `git rebase -i` reads: one item per line, full commit ids, `#` comments.
 * Replacement messages (which a git todo cannot hold) follow their item as comment lines
 * `# git-averse message: <JSON string>`, which git ignores and `fromTodo` reads back, so a plan
 * survives `fromTodo(plan.toTodo())` unchanged.
 */
import { parseOid, parseRefName } from '@git-averse/domain';
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import type { RebaseCommitAction } from './ports.js';
import type { PlanEntry, RebaseRange } from './types.js';

/** A commit entry of a plan. */
export type PlanCommitEntry = Extract<PlanEntry, { readonly oid: string }>;

/** The prefix of the comment lines that carry replacement messages. */
export const planMessagePrefix = '# git-averse message: ';

const commitActions: readonly RebaseCommitAction[] = [
  'pick',
  'reword',
  'edit',
  'squash',
  'fixup',
  'drop',
];

const shortVerbs: Readonly<Record<string, string>> = {
  p: 'pick',
  r: 'reword',
  e: 'edit',
  s: 'squash',
  f: 'fixup',
  d: 'drop',
  x: 'exec',
  b: 'break',
  l: 'label',
  t: 'reset',
  m: 'merge',
  u: 'update-ref',
};

// Control characters other than TAB.
// eslint-disable-next-line no-control-regex -- rejecting control characters is the point
const controlChars = /[\u0000-\u0008\u000a-\u001f\u007f]/;
const fullOid = /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/;
const hexPrefix = /^[0-9a-fA-F]{4,64}$/;

function planError(
  key: string,
  fallback: string,
  details: Readonly<Record<string, string | number>> = {},
): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: { key: `rewrite.plan.${key}`, fallback, params: details },
    details,
  });
}

/** One line of text: control characters (line breaks included) become spaces, trimmed. */
export function oneLine(s: string): string {
  // eslint-disable-next-line no-control-regex -- see controlChars
  return s.replace(/[\u0000-\u0008\u000a-\u001f\u007f]+/g, ' ').trim();
}

/** True for a commit entry. */
export function isCommitEntry(e: PlanEntry): e is PlanCommitEntry {
  return 'oid' in e;
}

/** A `label`/`reset`/`merge` head name git accepts (`refs/rewritten/<label>`). */
function isLabel(label: string): boolean {
  if (label === '' || /[\s#]/.test(label)) return false;
  return parseRefName(`refs/rewritten/${label}`).ok;
}

/** Normalises an entry: subjects are one trimmed line (absent when empty); exec is trimmed. */
function normalise(e: PlanEntry): PlanEntry {
  if (isCommitEntry(e)) {
    const subject = e.subject === undefined ? '' : oneLine(e.subject);
    return {
      action: e.action,
      oid: e.oid.toLowerCase(),
      ...(subject === '' ? {} : { subject }),
      ...(e.message === undefined ? {} : { message: e.message }),
      ...(e.fixupMessage === undefined ? {} : { fixupMessage: e.fixupMessage }),
    };
  }
  switch (e.action) {
    case 'exec':
      return { action: 'exec', command: e.command.trim() };
    case 'merge':
      return {
        action: 'merge',
        heads: [...e.heads],
        ...(e.original === undefined ? {} : { original: e.original.toLowerCase() }),
        ...(e.message === undefined ? {} : { message: e.message }),
      };
    case 'break':
    case 'label':
    case 'reset':
    case 'update-ref':
      return { ...e };
  }
}

function sameEntry(a: PlanEntry, b: PlanEntry): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** Options of {@link RebasePlan.fromTodo}. */
export interface FromTodoOptions {
  /** Expands an abbreviated commit id (as git writes them in an editor) to the full id. */
  readonly expand?: (prefix: string) => string | undefined;
  /** The range the plan applies to. */
  readonly range?: RebaseRange;
}

interface ParseState {
  readonly entries: PlanEntry[];
  /** Index of the entry the next message comment belongs to. */
  messageTarget: number | undefined;
}

/**
 * An interactive rebase plan. Instances are immutable; every edit returns a new plan. Edits may
 * produce plans that git would refuse (a `squash` first, a `reword` without a message): call
 * {@link RebasePlan.validate} before running one (`RebaseService.run` does).
 */
export class RebasePlan {
  /** The items in execution order. */
  readonly entries: readonly PlanEntry[];
  /** What the plan replays and where to (absent: given when it runs). */
  readonly range: RebaseRange | undefined;
  /** The commits the plan was made from, oldest first (to tell a plain rebase from an edit). */
  readonly original: readonly string[] | undefined;

  private constructor(
    entries: readonly PlanEntry[],
    range: RebaseRange | undefined,
    original: readonly string[] | undefined,
  ) {
    this.entries = Object.freeze(entries.map(normalise));
    this.range = range === undefined ? undefined : Object.freeze({ ...range });
    this.original = original === undefined ? undefined : Object.freeze([...original]);
  }

  /** A plan of `entries` as given (normalised, not validated). */
  static of(entries: readonly PlanEntry[], range?: RebaseRange): RebasePlan {
    return new RebasePlan(entries, range, undefined);
  }

  /** A plan that picks `commits` (oldest first) unchanged: the plain rebase of the range. */
  static fromCommits(
    commits: readonly { readonly oid: string; readonly subject?: string }[],
    range?: RebaseRange,
  ): RebasePlan {
    return new RebasePlan(
      commits.map((c) => ({
        action: 'pick',
        oid: c.oid,
        ...(c.subject === undefined ? {} : { subject: c.subject }),
      })),
      range,
      commits.map((c) => c.oid.toLowerCase()),
    );
  }

  /**
   * Parses a todo in git's syntax (long or one-letter commands, `fixup -C/-c`, `merge -C/-c`,
   * `noop`, `#` comments, CRLF line ends) plus the message comments `toTodo` writes.
   *
   * @returns Err with `InvalidArgument` naming the line for an unknown command, a missing or
   * unexpandable commit id, an invalid label or message comment.
   */
  static fromTodo(text: string, o: FromTodoOptions = {}): Result<RebasePlan> {
    const state: ParseState = { entries: [], messageTarget: undefined };
    const lines = text.split('\n');
    for (let i = 0; i < lines.length; i++) {
      const raw = (lines[i] ?? '').replace(/\r$/, '');
      const r = parseLine(raw.trim(), i + 1, state, o);
      if (!r.ok) return r;
    }
    return ok(new RebasePlan(state.entries, o.range, undefined));
  }

  /** The todo text (see the module comment); always renders, also an invalid plan. */
  toTodo(): string {
    const lines: string[] = [];
    for (const e of this.entries) {
      lines.push(renderEntry(e));
      const message = 'message' in e ? e.message : undefined;
      if (message !== undefined) lines.push(`${planMessagePrefix}${JSON.stringify(message)}`);
    }
    return lines.length === 0 ? '' : `${lines.join('\n')}\n`;
  }

  /**
   * Checks the plan as git and the engine will: at least one item; full commit ids; messages on
   * `reword` (required), on the last `squash`/`fixup` of a group and on a `merge` with its
   * original only; a `squash`/`fixup` needs an earlier commit; `exec` is one non-empty line;
   * labels and `update-ref` refs are valid; one message per commit.
   *
   * @returns this plan, or Err with `InvalidArgument` naming the item (`details.item`, 0-based).
   */
  validate(): Result<RebasePlan> {
    if (this.entries.length === 0) return err(planError('empty', 'The rebase plan is empty.'));
    const messages = new Set<string>();
    let hasBase = false;
    for (let i = 0; i < this.entries.length; i++) {
      const e = this.entries[i];
      if (e === undefined) continue;
      const r = checkEntry(e, i, this.entries[i + 1], hasBase, messages);
      if (!r.ok) return r;
      hasBase = r.value;
    }
    return ok(this);
  }

  /** The commit ids the plan keeps (every commit entry but `drop`), in order. */
  commits(): readonly string[] {
    return this.entries
      .filter(isCommitEntry)
      .filter((e) => e.action !== 'drop')
      .map((e) => e.oid);
  }

  /**
   * True when the plan is the unchanged pick list it was made from (`fromCommits`): running it
   * is a plain rebase, no interactive todo needed.
   */
  get isPlain(): boolean {
    const original = this.original;
    if (original?.length !== this.entries.length) return false;
    return this.entries.every(
      (e, i) =>
        isCommitEntry(e) &&
        e.action === 'pick' &&
        e.message === undefined &&
        e.fixupMessage === undefined &&
        e.oid === original[i],
    );
  }

  /** A copy for another range. */
  withRange(range: RebaseRange | undefined): RebasePlan {
    return new RebasePlan(this.entries, range, this.original);
  }

  /** Moves the item at `from` to position `to` (both 0-based). */
  move(from: number, to: number): Result<RebasePlan> {
    const a = this.#index(from);
    if (!a.ok) return a;
    const b = this.#index(to);
    if (!b.ok) return b;
    const next = [...this.entries];
    const [item] = next.splice(from, 1);
    if (item !== undefined) next.splice(to, 0, item);
    return ok(this.#with(next));
  }

  /** Sets the action of the commit item at `index` (dropping a message the action cannot carry). */
  setAction(index: number, action: RebaseCommitAction): Result<RebasePlan> {
    return this.#editCommit(index, (e) => ({
      action,
      oid: e.oid,
      ...(e.subject === undefined ? {} : { subject: e.subject }),
      ...(e.message !== undefined &&
      (action === 'reword' || action === 'squash' || action === 'fixup')
        ? { message: e.message }
        : {}),
      ...(action === 'fixup' && e.fixupMessage !== undefined
        ? { fixupMessage: e.fixupMessage }
        : {}),
    }));
  }

  /** `pick` the commit at `index`. */
  pick(index: number): Result<RebasePlan> {
    return this.setAction(index, 'pick');
  }

  /** `drop` the commit at `index`. */
  drop(index: number): Result<RebasePlan> {
    return this.setAction(index, 'drop');
  }

  /** `edit`: stop after the commit at `index` (to amend it). */
  edit(index: number): Result<RebasePlan> {
    return this.setAction(index, 'edit');
  }

  /** `reword` the commit at `index` with `message`. */
  reword(index: number, message: string): Result<RebasePlan> {
    return this.#editCommit(index, (e) => ({
      action: 'reword',
      oid: e.oid,
      ...(e.subject === undefined ? {} : { subject: e.subject }),
      message,
    }));
  }

  /** `squash` the commit at `index` into the one before (with the group's new message). */
  squash(index: number, message?: string): Result<RebasePlan> {
    return this.#editCommit(index, (e) => ({
      action: 'squash',
      oid: e.oid,
      ...(e.subject === undefined ? {} : { subject: e.subject }),
      ...(message === undefined ? {} : { message }),
    }));
  }

  /**
   * `fixup` the commit at `index` into the one before: its message is discarded, replaced by
   * `message`, or kept instead of the group's (`keepMessage`, `fixup -C`).
   */
  fixup(
    index: number,
    o: { readonly message?: string; readonly keepMessage?: boolean } = {},
  ): Result<RebasePlan> {
    return this.#editCommit(index, (e) => ({
      action: 'fixup',
      oid: e.oid,
      ...(e.subject === undefined ? {} : { subject: e.subject }),
      ...(o.message === undefined ? {} : { message: o.message }),
      ...(o.keepMessage === true ? { fixupMessage: 'use' as const } : {}),
    }));
  }

  /** Inserts `entry` before position `index` (`entries.length` appends). */
  insert(index: number, entry: PlanEntry): Result<RebasePlan> {
    if (!Number.isInteger(index) || index < 0 || index > this.entries.length) {
      return err(planError('index', 'No item {index} in the rebase plan.', { index }));
    }
    const next = [...this.entries];
    next.splice(index, 0, entry);
    return ok(this.#with(next));
  }

  /** Removes the item at `index` (for a commit, removing is dropping it). */
  remove(index: number): Result<RebasePlan> {
    const i = this.#index(index);
    if (!i.ok) return i;
    const next = [...this.entries];
    next.splice(index, 1);
    return ok(this.#with(next));
  }

  /** True when both plans have the same items (range ignored). */
  equals(other: RebasePlan): boolean {
    return (
      this.entries.length === other.entries.length &&
      this.entries.every((e, i) => {
        const o = other.entries[i];
        return o !== undefined && sameEntry(e, o);
      })
    );
  }

  #with(entries: readonly PlanEntry[]): RebasePlan {
    return new RebasePlan(entries, this.range, this.original);
  }

  #index(index: number): Result<number> {
    if (!Number.isInteger(index) || index < 0 || index >= this.entries.length) {
      return err(planError('index', 'No item {index} in the rebase plan.', { index }));
    }
    return ok(index);
  }

  #editCommit(index: number, f: (e: PlanCommitEntry) => PlanEntry): Result<RebasePlan> {
    const i = this.#index(index);
    if (!i.ok) return i;
    const e = this.entries[index];
    if (e === undefined || !isCommitEntry(e)) {
      return err(
        planError('notCommit', 'Item {index} of the rebase plan is not a commit.', { index }),
      );
    }
    const next = [...this.entries];
    next[index] = f(e);
    return ok(this.#with(next));
  }
}

function renderEntry(e: PlanEntry): string {
  if (isCommitEntry(e)) {
    let verb: string = e.action;
    if (e.action === 'fixup') {
      if (e.fixupMessage === 'use') verb = 'fixup -C';
      else if (e.message !== undefined) verb = 'fixup -c';
    }
    return e.subject === undefined ? `${verb} ${e.oid}` : `${verb} ${e.oid} ${e.subject}`;
  }
  switch (e.action) {
    case 'exec':
      return `exec ${e.command}`;
    case 'break':
      return 'break';
    case 'label':
    case 'reset':
      return `${e.action} ${e.label}`;
    case 'merge': {
      const flag =
        e.original === undefined ? '' : `${e.message === undefined ? '-C' : '-c'} ${e.original} `;
      return `merge ${flag}${e.heads.join(' ')}`;
    }
    case 'update-ref':
      return `update-ref ${e.ref}`;
  }
}

function lineError(line: number, key: string, fallback: string): Result<never> {
  return err(planError(key, `Line {line} of the todo: ${fallback}`, { line }));
}

function expandOid(token: string | undefined, line: number, o: FromTodoOptions): Result<string> {
  if (token === undefined || !hexPrefix.test(token)) {
    return lineError(line, 'todoOid', 'a commit id is missing.');
  }
  const lower = token.toLowerCase();
  if (fullOid.test(lower)) return ok(lower);
  const expanded = o.expand?.(lower);
  if (expanded === undefined || !fullOid.test(expanded.toLowerCase())) {
    return lineError(line, 'todoAbbrev', 'the abbreviated commit id is unknown.');
  }
  return ok(expanded.toLowerCase());
}

function parseMessageComment(trimmed: string, line: number, state: ParseState): Result<void> {
  const target = state.messageTarget;
  const entry = target === undefined ? undefined : state.entries[target];
  if (target === undefined || entry === undefined) {
    return lineError(line, 'todoMessage', 'a message comment must follow a commit or merge.');
  }
  let message: unknown;
  try {
    message = JSON.parse(trimmed.slice(planMessagePrefix.length));
  } catch {
    // An unparsable message comment is input, not a defect.
    message = undefined;
  }
  if (typeof message !== 'string') {
    return lineError(line, 'todoMessage', 'the message comment is not a JSON string.');
  }
  if (!isCommitEntry(entry) && entry.action !== 'merge') {
    return lineError(line, 'todoMessage', 'a message comment must follow a commit or merge.');
  }
  state.entries[target] = { ...entry, message };
  state.messageTarget = undefined;
  return ok(undefined);
}

function parseLine(
  trimmed: string,
  line: number,
  state: ParseState,
  o: FromTodoOptions,
): Result<void> {
  if (trimmed.startsWith(planMessagePrefix.trimEnd())) {
    return parseMessageComment(trimmed, line, state);
  }
  if (trimmed === '' || trimmed.startsWith('#')) return ok(undefined);
  state.messageTarget = undefined;
  const tokens = trimmed.split(/[ \t]+/);
  const first = tokens[0] ?? '';
  const verb = shortVerbs[first] ?? first;
  // The text after the first `from` tokens, inner whitespace kept (subjects may hold tabs).
  const rest = (from: number): string => {
    let at = 0;
    for (let i = 0; i < from; i++) {
      at = trimmed.slice(at).search(/[^ \t]/) + at;
      const end = trimmed.slice(at).search(/[ \t]/);
      at = end < 0 ? trimmed.length : at + end;
    }
    return trimmed.slice(at).trim();
  };
  if (verb === 'noop') return ok(undefined);
  const action = commitActions.find((a) => a === verb);
  if (action !== undefined) {
    let at = 1;
    let fixupMessage: 'use' | undefined;
    if (verb === 'fixup' && (tokens[1] === '-C' || tokens[1] === '-c')) {
      // `-C` keeps this commit's message; `-c` (edit it) is expressed by a message comment.
      if (tokens[1] === '-C') fixupMessage = 'use';
      at = 2;
    }
    const oid = expandOid(tokens[at], line, o);
    if (!oid.ok) return oid;
    const subject = rest(at + 1);
    state.entries.push({
      action,
      oid: oid.value,
      ...(subject === '' ? {} : { subject }),
      ...(fixupMessage === undefined ? {} : { fixupMessage }),
    });
    state.messageTarget = state.entries.length - 1;
    return ok(undefined);
  }
  switch (verb) {
    case 'exec': {
      const command = trimmed.slice(first.length).trim();
      if (command === '') return lineError(line, 'todoExec', 'exec needs a command.');
      state.entries.push({ action: 'exec', command });
      return ok(undefined);
    }
    case 'break':
      state.entries.push({ action: 'break' });
      return ok(undefined);
    case 'label':
    case 'reset': {
      const label = tokens[1];
      if (label === undefined || !isLabel(label)) {
        return lineError(line, 'todoLabel', 'the label is invalid.');
      }
      state.entries.push({ action: verb, label });
      return ok(undefined);
    }
    case 'merge':
      return parseMerge(tokens, line, state, o);
    case 'update-ref': {
      const ref = tokens[1];
      if (ref === undefined || !ref.startsWith('refs/') || !parseRefName(ref).ok) {
        return lineError(line, 'todoRef', 'update-ref needs a full ref name.');
      }
      state.entries.push({ action: 'update-ref', ref });
      return ok(undefined);
    }
    default:
      return lineError(line, 'todoCommand', 'unknown command.');
  }
}

function parseMerge(
  tokens: readonly string[],
  line: number,
  state: ParseState,
  o: FromTodoOptions,
): Result<void> {
  let at = 1;
  let original: string | undefined;
  if (tokens[1] === '-C' || tokens[1] === '-c') {
    const oid = expandOid(tokens[2], line, o);
    if (!oid.ok) return oid;
    original = oid.value;
    at = 3;
  }
  const heads: string[] = [];
  for (const t of tokens.slice(at)) {
    if (t.startsWith('#')) break;
    if (!isLabel(t)) return lineError(line, 'todoLabel', 'the label is invalid.');
    heads.push(t);
  }
  if (heads.length === 0) return lineError(line, 'todoMerge', 'merge needs a head.');
  state.entries.push({
    action: 'merge',
    heads,
    ...(original === undefined ? {} : { original }),
  });
  state.messageTarget = original === undefined ? undefined : state.entries.length - 1;
  return ok(undefined);
}

function checkMessage(message: string, item: number): Result<void> {
  if (message.includes('\0')) {
    return err(planError('messageNul', 'The message of item {item} contains NUL.', { item }));
  }
  if (message.trim() === '') {
    return err(planError('messageEmpty', 'The message of item {item} is empty.', { item }));
  }
  return ok(undefined);
}

/** Checks one item; returns whether a later squash/fixup has something to fold into. */
function checkEntry(
  e: PlanEntry,
  i: number,
  next: PlanEntry | undefined,
  hasBase: boolean,
  messages: Set<string>,
): Result<boolean> {
  if (isCommitEntry(e)) {
    if (!fullOid.test(e.oid) || !parseOid(e.oid).ok) {
      return err(planError('oid', 'Item {item} needs a full commit id.', { item: i }));
    }
    const folding = e.action === 'squash' || e.action === 'fixup';
    if (folding && !hasBase) {
      return err(
        planError('squashFirst', 'Item {item} has no earlier commit to fold into.', { item: i }),
      );
    }
    const groupEnd =
      folding && !(next !== undefined && (next.action === 'squash' || next.action === 'fixup'));
    if (e.action === 'reword' && e.message === undefined) {
      return err(planError('rewordMessage', 'Item {item} (reword) needs a message.', { item: i }));
    }
    if (e.fixupMessage !== undefined && e.action !== 'fixup') {
      return err(planError('fixupOnly', 'Item {item}: only fixup keeps a message.', { item: i }));
    }
    if (e.message !== undefined) {
      if (!(e.action === 'reword' || groupEnd)) {
        return err(
          planError('messageNotAllowed', 'Item {item} cannot carry a message.', { item: i }),
        );
      }
      if (e.action === 'fixup' && e.fixupMessage === 'use') {
        return err(
          planError('fixupMessage', 'Item {item} cannot both keep and set a message.', { item: i }),
        );
      }
      const m = checkMessage(e.message, i);
      if (!m.ok) return m;
      if (messages.has(e.oid)) {
        return err(planError('duplicateMessage', 'Item {item} repeats a commit.', { item: i }));
      }
      messages.add(e.oid);
    }
    return ok(hasBase || e.action !== 'drop');
  }
  switch (e.action) {
    case 'exec':
      if (e.command.trim() === '' || controlChars.test(e.command)) {
        return err(planError('exec', 'Item {item} needs a one-line command.', { item: i }));
      }
      return ok(hasBase);
    case 'break':
      return ok(hasBase);
    case 'label':
      return isLabel(e.label)
        ? ok(hasBase)
        : err(planError('label', 'Item {item} has an invalid label.', { item: i }));
    case 'reset':
      return isLabel(e.label)
        ? ok(true)
        : err(planError('label', 'Item {item} has an invalid label.', { item: i }));
    case 'merge': {
      if (e.heads.length === 0 || !e.heads.every(isLabel)) {
        return err(planError('mergeHeads', 'Item {item} needs valid heads.', { item: i }));
      }
      if (e.original !== undefined && !fullOid.test(e.original)) {
        return err(planError('oid', 'Item {item} needs a full commit id.', { item: i }));
      }
      if (e.message !== undefined) {
        if (e.original === undefined) {
          return err(
            planError('mergeMessage', 'Item {item} needs the original merge for a message.', {
              item: i,
            }),
          );
        }
        const m = checkMessage(e.message, i);
        if (!m.ok) return m;
        if (messages.has(e.original)) {
          return err(planError('duplicateMessage', 'Item {item} repeats a commit.', { item: i }));
        }
        messages.add(e.original);
      }
      return ok(true);
    }
    case 'update-ref':
      return e.ref.startsWith('refs/') && parseRefName(e.ref).ok
        ? ok(hasBase)
        : err(planError('updateRef', 'Item {item} needs a full ref name.', { item: i }));
  }
}
