/** Public records of the working-file service (features F-144 backend, F-037). */
import type { EolStyle, TextEncodingName } from '@git-averse/domain';
import type { CallOptions } from '@git-averse/kernel';

import type { RunOptions } from '../commands/index.js';

/** Encodings a file can be saved in (`binary` is read-only: it means "not text"). */
export type WritableEncoding = 'utf-8' | 'utf-16le' | 'utf-16be' | 'latin1';

/** The encodings {@link WritableEncoding} lists, for validation. */
export const writableEncodings: readonly WritableEncoding[] = [
  'utf-8',
  'utf-16le',
  'utf-16be',
  'latin1',
];

/** Line endings of a save: rewrite to LF or CRLF, or keep the content's endings as they are. */
export type WriteEol = 'lf' | 'crlf' | 'keep';

/** The line-ending choices of {@link WriteEol}, for validation. */
export const writeEols: readonly WriteEol[] = ['lf', 'crlf', 'keep'];

/**
 * What identifies the state of a file for stale-write detection: the modification time and the
 * size reported by the file system. Plain JSON.
 */
export interface FileVersion {
  readonly mtimeMs: number;
  readonly size: number;
}

/** A file of the worktree as read for editing. */
export interface WorkingFile {
  /** Repository-relative path with forward slashes. */
  readonly path: string;
  /** True when the bytes are not text (NUL bytes, mostly control characters): `content` is empty. */
  readonly binary: boolean;
  /** The decoded text with its original line endings (`''` for a binary file). */
  readonly content: string;
  /** Detected (or hinted) encoding; `binary` for binary files. */
  readonly encoding: TextEncodingName;
  /** Whether the bytes started with a byte order mark (not part of `content`). */
  readonly bom: boolean;
  /** Line endings found in `content`. */
  readonly eol: EolStyle;
  /** True when some bytes could not be represented and became U+FFFD: saving would change them. */
  readonly lossy: boolean;
  /** True when the path is a symbolic link inside the worktree (such files cannot be written). */
  readonly symlink: boolean;
  /** Pass it back as `expected` when saving to detect changes made in between. */
  readonly version: FileVersion;
}

/** Options of {@link WorkingFileService.read}. */
export interface ReadFileOptions extends CallOptions {
  /** Preferred encoding, honoured when the bytes decode losslessly with it. */
  readonly encoding?: string;
  /** Largest file read, in bytes (default {@link defaultMaxFileBytes}). */
  readonly maxBytes?: number;
}

/** Options of {@link WorkingFileService.write}. */
export interface WriteFileOptions {
  readonly encoding: WritableEncoding;
  readonly eol: WriteEol;
  /** Write a byte order mark (UTF-8 and UTF-16 only; default false). */
  readonly bom?: boolean;
  /** Stage the file after writing it (one undo step covers both). Default false. */
  readonly stage?: boolean;
  /**
   * The version the editor loaded: the save fails with `Stale` when the file changed since.
   * `null` means the file must not exist. Omitted: no check.
   */
  readonly expected?: FileVersion | null;
}

/** The value of a successful save (plain JSON, journaled for undo). */
export interface WrittenFile {
  readonly path: string;
  /** The file did not exist before. */
  readonly created: boolean;
  /** False when the bytes were identical to the file's content (nothing was rewritten). */
  readonly changed: boolean;
  /** Bytes written. */
  readonly bytes: number;
  readonly staged: boolean;
  /** Directories the save created, outermost first. */
  readonly createdDirs: readonly string[];
  /** Fingerprint of the bytes before (`null`: the file did not exist) and after. */
  readonly before: string | null;
  readonly after: string;
  /** Tree of the index after staging (`null` when not staged or not computable). */
  readonly indexAfter: string | null;
  /** The new version of the file, for the next `expected`. */
  readonly version: FileVersion;
}

/** How a file differs from a version seen earlier. */
export type ExternalChange = 'unchanged' | 'modified' | 'deleted' | 'created';

/** Default cap for reading and writing, in bytes. */
export const defaultMaxFileBytes = 16 * 1024 * 1024;

/** The command kind of a save (see the deviation notes in `index.ts`). */
export const fileWriteKind = 'file.write';

/** Run options of {@link WorkingFileService.write}. */
export type WriteRunOptions = RunOptions;
