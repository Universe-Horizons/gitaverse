/**
 * Rendering and validation of an interactive rebase todo ({@link RebaseTodo}) into the text
 * `git rebase -i` reads, plus the commit messages the editor bridge must supply.
 */
import { parseOid, parseRefName, type Oid } from '@git-averse/domain';
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import type { RebaseTodo, RebaseTodoItem } from './types.js';

/** A rendered todo: the text for git, and the messages keyed by the commit id git reports. */
export interface RenderedTodo {
  readonly text: string;
  /** Commit id (as written in the todo) → replacement message (LF line ends). */
  readonly messages: ReadonlyMap<Oid, string>;
}

function invalid(key: string, fallback: string, index: number): AppError {
  return AppError.create({
    code: 'InvalidArgument',
    message: {
      key: `error.rewrite.todo.${key}`,
      fallback,
      params: { item: index + 1 },
    },
    details: { item: index },
  });
}

// Control characters other than TAB.
// eslint-disable-next-line no-control-regex
const controlChars = /[\u0000-\u0008\u000a-\u001f\u007f]/;

/** One line of text (line breaks and other control characters become spaces). */
function oneLine(s: string): string {
  // eslint-disable-next-line no-control-regex
  return s.replace(/[\u0000-\u0008\u000a-\u001f\u007f]+/g, ' ').trim();
}

/** Normalises a message for a commit: LF line ends, ends with one LF. */
export function normaliseMessage(message: string): string {
  const lf = message.replace(/\r\n?/g, '\n');
  return lf.endsWith('\n') ? lf : `${lf}\n`;
}

/** A `label`/`reset`/`merge` head name: what git accepts as `refs/rewritten/<label>`. */
function isLabel(label: string): boolean {
  if (typeof label !== 'string' || label === '' || /[\s#]/.test(label)) return false;
  return parseRefName(`refs/rewritten/${label}`).ok;
}

function isCommitItem(
  item: RebaseTodoItem,
): item is Extract<RebaseTodoItem, { readonly oid: Oid }> {
  return 'oid' in item;
}

function checkOid(oid: unknown, index: number): Result<Oid> {
  const parsed = typeof oid === 'string' ? parseOid(oid) : parseOid('');
  return parsed.ok ? parsed : err(invalid('oid', 'Todo item {item} needs a commit id.', index));
}

function checkMessage(message: string, index: number): Result<string> {
  if (typeof message !== 'string' || message.includes('\0')) {
    return err(invalid('messageNul', 'The message of todo item {item} is invalid.', index));
  }
  if (message.trim() === '') {
    return err(invalid('messageEmpty', 'The message of todo item {item} is empty.', index));
  }
  return ok(normaliseMessage(message));
}

/**
 * Renders `todo` as git's todo text (one item per line, full commit ids) and collects the
 * messages to supply. Validation (nothing is written for an invalid todo):
 *
 * - at least one item; commit ids are full object ids; labels are valid ref components;
 * - `exec` commands are one non-empty line without control characters;
 * - `message` is allowed on `reword` (required there), on the last `squash`/`fixup` of a group
 *   and on a `merge` with `original`; never on `pick`, `edit` or `drop`;
 * - a `squash`/`fixup` needs a commit to fold into before it;
 * - one message per commit id.
 */
export function renderTodo(todo: RebaseTodo): Result<RenderedTodo> {
  const list: unknown = todo;
  if (!Array.isArray(list) || todo.length === 0) {
    return err(
      AppError.create({
        code: 'InvalidArgument',
        message: { key: 'error.rewrite.todo.empty', fallback: 'The rebase todo is empty.' },
      }),
    );
  }
  const lines: string[] = [];
  const messages = new Map<Oid, string>();
  let hasBase = false;
  for (let i = 0; i < todo.length; i++) {
    const item = todo[i];
    if (item === undefined) continue;
    const next = todo[i + 1];
    if (isCommitItem(item)) {
      const oid = checkOid(item.oid, i);
      if (!oid.ok) return oid;
      const folding = item.action === 'squash' || item.action === 'fixup';
      if (folding && !hasBase) {
        return err(
          invalid('squashFirst', 'Todo item {item} has no earlier commit to fold into.', i),
        );
      }
      const groupEnd =
        folding && !(next !== undefined && (next.action === 'squash' || next.action === 'fixup'));
      if (item.action === 'reword' && item.message === undefined) {
        return err(invalid('rewordMessage', 'Todo item {item} (reword) needs a message.', i));
      }
      if (item.message !== undefined) {
        if (!(item.action === 'reword' || groupEnd)) {
          return err(invalid('messageNotAllowed', 'Todo item {item} cannot carry a message.', i));
        }
        if (item.action === 'fixup' && item.fixupMessage === 'use') {
          return err(
            invalid('fixupMessage', 'Todo item {item} cannot both keep and set a message.', i),
          );
        }
        const message = checkMessage(item.message, i);
        if (!message.ok) return message;
        if (messages.has(oid.value)) {
          return err(invalid('duplicateMessage', 'Todo item {item} repeats a commit.', i));
        }
        messages.set(oid.value, message.value);
      }
      if (item.fixupMessage !== undefined && item.action !== 'fixup') {
        return err(invalid('fixupOnly', 'Todo item {item}: only fixup keeps a message.', i));
      }
      let verb: string = item.action;
      if (item.action === 'fixup') {
        if (item.fixupMessage === 'use') verb = 'fixup -C';
        else if (item.message !== undefined) verb = 'fixup -c';
      }
      const subject = item.subject === undefined ? '' : oneLine(item.subject);
      lines.push(subject === '' ? `${verb} ${oid.value}` : `${verb} ${oid.value} ${subject}`);
      if (item.action !== 'drop') hasBase = true;
      continue;
    }
    switch (item.action) {
      case 'exec': {
        const command = typeof item.command === 'string' ? item.command.trim() : '';
        if (command === '' || controlChars.test(command)) {
          return err(invalid('exec', 'Todo item {item} needs a one-line command.', i));
        }
        lines.push(`exec ${command}`);
        break;
      }
      case 'break':
        lines.push('break');
        break;
      case 'label':
      case 'reset': {
        if (!isLabel(item.label)) {
          return err(invalid('label', 'Todo item {item} has an invalid label.', i));
        }
        lines.push(`${item.action} ${item.label}`);
        // `reset` moves HEAD to a commit; later squashes fold into what follows it.
        if (item.action === 'reset') hasBase = true;
        break;
      }
      case 'merge': {
        if (!Array.isArray(item.heads) || item.heads.length === 0) {
          return err(invalid('mergeHeads', 'Todo item {item} needs at least one head.', i));
        }
        if (!item.heads.every(isLabel)) {
          return err(invalid('label', 'Todo item {item} has an invalid label.', i));
        }
        let flags = '';
        if (item.original !== undefined) {
          const oid = checkOid(item.original, i);
          if (!oid.ok) return oid;
          if (item.message !== undefined) {
            const message = checkMessage(item.message, i);
            if (!message.ok) return message;
            if (messages.has(oid.value)) {
              return err(invalid('duplicateMessage', 'Todo item {item} repeats a commit.', i));
            }
            messages.set(oid.value, message.value);
          }
          flags = `${item.message === undefined ? '-C' : '-c'} ${oid.value} `;
        } else if (item.message !== undefined) {
          return err(
            invalid('mergeMessage', 'Todo item {item} needs the original merge for a message.', i),
          );
        }
        lines.push(`merge ${flags}${item.heads.join(' ')}`);
        hasBase = true;
        break;
      }
      case 'update-ref': {
        const ref = typeof item.ref === 'string' ? parseRefName(item.ref) : parseRefName('');
        if (!ref.ok || !ref.value.startsWith('refs/')) {
          return err(invalid('updateRef', 'Todo item {item} needs a full ref name.', i));
        }
        lines.push(`update-ref ${ref.value}`);
        break;
      }
      default:
        return err(invalid('action', 'Todo item {item} has an unknown action.', i));
    }
  }
  return ok({ text: `${lines.join('\n')}\n`, messages });
}

/** Candidate comment characters, most familiar first. */
const commentCandidates = ['#', ';', '%', '@', '!', '&', '|', '~', '^', '$'] as const;

/**
 * A comment character that starts no line of any message, so that git's message clean-up
 * (`strip`, which drops comment lines) keeps every line; `undefined` when there are no
 * messages (git's default is kept).
 *
 * @returns Err with `InvalidArgument` when every candidate starts some line.
 */
export function chooseCommentChar(messages: Iterable<string>): Result<string | undefined> {
  const firstChars = new Set<string>();
  let any = false;
  for (const m of messages) {
    any = true;
    for (const line of m.split('\n')) if (line !== '') firstChars.add(line.charAt(0));
  }
  if (!any) return ok(undefined);
  const free = commentCandidates.find((c) => !firstChars.has(c));
  if (free !== undefined) return ok(free);
  return err(
    AppError.create({
      code: 'InvalidArgument',
      message: {
        key: 'error.rewrite.todo.commentChar',
        fallback: 'The messages start lines with every possible comment character.',
      },
    }),
  );
}
