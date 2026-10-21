/**
 * `ProgressParser`: git's `--progress` stderr as {@link ProgressEvent}s.
 *
 * git redraws a meter in place by ending each update with `\r` and finishes it with `\n`
 * (`progress.c`); the server's meters arrive through the sideband prefixed with `remote: ` and
 * padded with spaces (or `ESC[K` when `TERM` is set). Every `\r`- or `\n`-terminated line is
 * one record, so the parser is independent of how stderr was chunked.
 */
import type { StreamingParser } from '@git-averse/git-cli-parsers';
import { invariant, ok, redact, type Result } from '@git-averse/kernel';

import type {
  ProgressEvent,
  ProgressMessage,
  ProgressPhase,
  ProgressSource,
  ProgressUpdate,
} from './types.js';

const CR = 0x0d;
const LF = 0x0a;

/** Longest line kept (UTF-16 units); longer lines are cut, so the buffer stays bounded. */
export const maxProgressLineBytes = 16 * 1024;

const titlePhases: Readonly<Record<string, ProgressPhase>> = {
  'enumerating objects': 'enumerating',
  'counting objects': 'counting',
  'compressing objects': 'compressing',
  'receiving objects': 'receiving',
  'resolving deltas': 'resolving',
  'unpacking objects': 'unpacking',
  'writing objects': 'writing',
  'updating files': 'checkingOut',
  'checking out files': 'checkingOut',
  'checking connectivity': 'connectivity',
  'filtering content': 'filtering',
};

// eslint-disable-next-line no-control-regex
const ansiSequence = /\u001b\[[0-9;]*[A-Za-z]/g;
const unitFactor: Readonly<Record<string, number>> = {
  bytes: 1,
  KiB: 1024,
  MiB: 1024 ** 2,
  GiB: 1024 ** 3,
  TiB: 1024 ** 4,
};
const size = String.raw`(\d+(?:\.\d+)?) (bytes|KiB|MiB|GiB|TiB)`;
/** `Title:  40% (2/5)[, 1.20 MiB | 600.00 KiB/s][, done.]` */
const percentMeter = new RegExp(
  String.raw`^([A-Za-z][A-Za-z ]{0,47}):\s+(\d{1,3})% \((\d+)/(\d+)\)` +
    String.raw`(?:, ${size}(?: \| ${size}/s)?)?(, done\.?)?$`,
);
/** `Title: 5[, 1.20 MiB | 600.00 KiB/s][, done.]` */
const countMeter = new RegExp(
  String.raw`^([A-Za-z][A-Za-z ]{0,47}): (\d+)(?:, ${size}(?: \| ${size}/s)?)?(, done\.?)?$`,
);

function bytesOf(value: string | undefined, unit: string | undefined): number | null {
  if (value === undefined || unit === undefined) return null;
  const factor = unitFactor[unit] ?? 1;
  return Math.round(Number(value) * factor);
}

function phaseOf(title: string): ProgressPhase {
  return titlePhases[title.toLowerCase()] ?? 'other';
}

function redactedText(s: string): string {
  const r = redact(s);
  return typeof r === 'string' ? r : '';
}

/**
 * Parses one complete line (terminator removed). Returns `undefined` for blank lines.
 * Exported for the golden and property tests.
 */
export function parseProgressLine(raw: string): ProgressEvent | undefined {
  let line = raw.replace(ansiSequence, '');
  let source: ProgressSource = 'local';
  if (line.startsWith('remote:')) {
    source = 'remote';
    line = line.slice('remote:'.length).replace(/^ /, '');
  }
  line = line.trimEnd();
  if (line.trim() === '') return undefined;
  const pm = percentMeter.exec(line);
  if (pm !== null) {
    const [, title = '', pct = '0', cur = '0', tot = '0', b, bu, r, ru, done] = pm;
    const update: ProgressUpdate = {
      kind: 'progress',
      source,
      phase: phaseOf(title),
      title,
      current: Number(cur),
      total: Number(tot),
      percent: Math.min(100, Number(pct)),
      bytes: bytesOf(b, bu),
      bytesPerSecond: bytesOf(r, ru),
      done: done !== undefined,
    };
    return update;
  }
  const cm = countMeter.exec(line);
  if (cm !== null) {
    const [, title = '', cur = '0', b, bu, r, ru, done] = cm;
    const phase = phaseOf(title);
    // A count-only line is a meter only for known titles ("Total: 3" is not a meter).
    if (phase !== 'other') {
      return {
        kind: 'progress',
        source,
        phase,
        title,
        current: Number(cur),
        total: null,
        percent: null,
        bytes: bytesOf(b, bu),
        bytesPerSecond: bytesOf(r, ru),
        done: done !== undefined,
      };
    }
  }
  const message: ProgressMessage = { kind: 'message', source, text: redactedText(line) };
  return message;
}

/**
 * Chunk-safe parser of `--progress` stderr into {@link ProgressEvent}s (implements the
 * `git-cli-parsers` `StreamingParser` contract).
 *
 * Lines end at `\r` or `\n` (`\r\n` counts once). Decoding is UTF-8 (lossy) per complete line,
 * so multi-byte characters split across chunks are preserved. A line longer than
 * {@link maxProgressLineBytes} is cut at that length and the rest of it is skipped, so memory
 * stays bounded. Message text is redacted (URL credentials). The parser never fails: unknown
 * lines are messages. Single use: `push` after `end` is a defect.
 */
export class ProgressParser implements StreamingParser<ProgressEvent> {
  #pending: Uint8Array[] = [];
  #pendingSize = 0;
  #skipping = false;
  #lastWasCr = false;
  #ended = false;
  readonly #decoder = new TextDecoder('utf-8', { fatal: false });

  push(chunk: Uint8Array): readonly ProgressEvent[] {
    invariant(!this.#ended, 'ProgressParser.push after end()');
    const out: ProgressEvent[] = [];
    let start = 0;
    for (let i = 0; i < chunk.length; i++) {
      const b = chunk[i];
      if (b !== CR && b !== LF) continue;
      const crlf = b === LF && this.#lastWasCr && i === start && this.#pendingSize === 0;
      this.#lastWasCr = b === CR;
      if (!crlf) this.#append(chunk.subarray(start, i));
      if (!crlf) this.#flushLine(out);
      start = i + 1;
    }
    if (start < chunk.length) {
      this.#lastWasCr = false;
      this.#append(chunk.subarray(start));
    }
    return out;
  }

  end(): Result<readonly ProgressEvent[]> {
    invariant(!this.#ended, 'ProgressParser.end called twice');
    this.#ended = true;
    const out: ProgressEvent[] = [];
    if (this.#pendingSize > 0 || this.#skipping) this.#flushLine(out);
    return ok(out);
  }

  /** Parses a complete stderr capture (fresh parser). */
  parseAll(bytes: Uint8Array): Result<ProgressEvent[]> {
    const first = this.push(bytes);
    const rest = this.end();
    return rest.ok ? ok([...first, ...rest.value]) : rest;
  }

  #append(part: Uint8Array): void {
    if (part.length === 0 || this.#skipping) return;
    const room = maxProgressLineBytes - this.#pendingSize;
    if (part.length > room) {
      this.#pending.push(part.slice(0, room));
      this.#pendingSize += room;
      this.#skipping = true;
      return;
    }
    this.#pending.push(part.slice());
    this.#pendingSize += part.length;
  }

  #flushLine(out: ProgressEvent[]): void {
    const bytes = new Uint8Array(this.#pendingSize);
    let at = 0;
    for (const p of this.#pending) {
      bytes.set(p, at);
      at += p.length;
    }
    this.#pending = [];
    this.#pendingSize = 0;
    this.#skipping = false;
    const event = parseProgressLine(this.#decoder.decode(bytes));
    if (event !== undefined) out.push(event);
  }
}
