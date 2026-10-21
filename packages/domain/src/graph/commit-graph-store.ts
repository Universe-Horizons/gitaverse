import { invariant } from '@git-averse/kernel';

import { oidToBytes, type Oid } from '../model/index.js';

import { AuthorTable } from './author-table.js';
import { OidIndex, type OidKeySource } from './oid-index.js';
import { NO_ROW, grownU16, grownU32, grownU8, hexOf, u16, u32 } from './typed.js';
import type { ColumnarBatch } from './types.js';

/**
 * Read-only view of a commit graph: rows in display order (row 0 is the newest), each with its
 * OID, parents, interned author, author time, subject and merge flag.
 *
 * Every row accessor takes a row number `0 <= i < length`; anything else is a defect
 * (invariant failure). The view is what layouts, decorators and services see; only the owner
 * of the concrete store mutates it.
 */
export interface GraphStoreView {
  /** Number of loaded rows. */
  readonly length: number;
  /** Object id length in bytes: 20 (sha1) or 32 (sha256). */
  readonly oidLen: 20 | 32;
  /** Row of `oid` (hex OID or raw bytes), or -1 when it is not loaded. */
  indexOf(oid: Oid | Uint8Array): number;
  oidAt(i: number): Oid;
  /**
   * Parent rows of row `i`, first parent first. A parent that is not loaded (yet) is
   * `0xFFFFFFFF`; it is filled in when a later batch loads it. The array is a view into the
   * store: do not modify it, and do not keep it across mutations.
   */
  parentsOf(i: number): Uint32Array;
  /**
   * OID of parent `slot` of row `i`, whether or not that parent is loaded.
   *
   * Addition to the plan's interface: an incremental layout needs it to recognise two lines
   * heading to the same not-yet-loaded parent (see the module notes in `index.ts`).
   */
  parentOidAt(i: number, slot: number): Oid;
  /** Author id in {@link authors}. */
  authorAt(i: number): number;
  /** Author time in Unix seconds (clamped to `0 .. 2^32 - 1`). */
  timeAt(i: number): number;
  subjectAt(i: number): string;
  isMergeAt(i: number): boolean;
  /**
   * Bytes held by the typed columns and the OID index. Subject strings and author identities
   * live in the JavaScript heap and are not counted.
   */
  readonly bytes: number;
  readonly authors: AuthorTable;
}

/** Options of {@link CommitGraphStore}. */
export interface CommitGraphStoreOptions {
  readonly oidLen: 20 | 32;
  /** Rows to allocate up front (for example the initial page size); grows by 1.5x after. */
  readonly initialCapacity?: number;
}

const DEFAULT_CAPACITY = 1024;
/** Runtime check for callers outside the type system (the type already says 20 | 32). */
const validOidLens: readonly number[] = [20, 32];
const MERGE_FLAG = 1;
const MAX_TIME = 0xffffffff;
/** Average parents per row assumed when sizing the parents column. */
const PARENT_RATIO = 1.125;

/** A row range `[from, to)`. */
export interface RowRange {
  readonly from: number;
  readonly to: number;
}

function clampTime(t: number): number {
  if (!(t > 0)) return 0;
  return t >= MAX_TIME ? MAX_TIME : Math.floor(t);
}

/** Validates the CSR shape of a batch; a malformed batch is a producer defect. */
function checkBatch(batch: ColumnarBatch, oidLen: 20 | 32): void {
  const { count } = batch;
  invariant(batch.oidLen === oidLen, `ColumnarBatch: oidLen ${batch.oidLen} != store ${oidLen}`);
  invariant(Number.isInteger(count) && count >= 0, 'ColumnarBatch: bad count');
  invariant(batch.oids.length >= count * oidLen, 'ColumnarBatch: oids too short');
  const offsets = batch.parentOffsets;
  invariant(
    offsets.length === count + 1 || (offsets.length === count && count > 0) || count === 0,
    'ColumnarBatch: parentOffsets must have count + 1 entries',
  );
  const totalParents = batch.parentOids.length / oidLen;
  invariant(Number.isInteger(totalParents), 'ColumnarBatch: parentOids not a multiple of oidLen');
  let prev = 0;
  for (let k = 0; k < offsets.length; k += 1) {
    const o = u32(offsets, k);
    invariant(o >= prev && o <= totalParents, 'ColumnarBatch: parentOffsets not monotonic');
    prev = o;
  }
  invariant(
    batch.authorTimes.length >= count &&
      batch.authorNames.length >= count &&
      batch.authorEmails.length >= count &&
      batch.subjects.length >= count &&
      batch.isMerge.length >= count,
    'ColumnarBatch: a column is shorter than count',
  );
}

function parentRange(batch: ColumnarBatch, k: number): RowRange {
  const offsets = batch.parentOffsets;
  const from = u32(offsets, k);
  const to = k + 1 < offsets.length ? u32(offsets, k + 1) : batch.parentOids.length / batch.oidLen;
  return { from, to };
}

/**
 * Columnar, append/prepend-only store of the loaded commit graph.
 *
 * Per row it keeps the packed OID, a CSR slice of parent rows (`Uint32Array`), the author time
 * (`Uint32Array`, seconds), the interned author id (`Uint16Array`, widened to `Uint32Array`
 * past 65 536 authors), a flag byte and the subject string, plus an open-addressing
 * {@link OidIndex} that borrows the OID column. About 37 bytes per sha1 row plus the index
 * (5-10 bytes), see `bytes`.
 *
 * Parents that are not loaded are `0xFFFFFFFF` and recorded in a pending side table keyed by
 * OID; a later `append` or `prepend` that loads them patches every waiting slot.
 * {@link pendingParents} lists them (the frontier of the walk).
 *
 * Commits already present are skipped, so overlapping batches are harmless; the returned range
 * covers only the rows actually added.
 */
export class CommitGraphStore implements GraphStoreView {
  readonly oidLen: 20 | 32;
  readonly authors = new AuthorTable();

  #length = 0;
  #capacity: number;
  #oids: Uint8Array;
  /** CSR: parents of row i are `#parents[#parentStart[i] .. #parentStart[i + 1])`. */
  #parentStart: Uint32Array;
  #parents: Uint32Array;
  #times: Uint32Array;
  #authorIds: Uint16Array | Uint32Array;
  #flags: Uint8Array;
  #subjects: string[] = [];
  readonly #index: OidIndex;

  /** Pending parents: OID -> group; a group lists the parent slots waiting for that OID. */
  #pendingIndex: OidIndex;
  #pendingGroups: (number[] | undefined)[] = [];
  #pendingOids: Oid[] = [];
  #pendingLive = 0;
  /** Parent slot position -> pending group. */
  #slotGroup = new Map<number, number>();

  constructor(opts: CommitGraphStoreOptions) {
    invariant(validOidLens.includes(opts.oidLen), 'CommitGraphStore: oidLen must be 20 or 32');
    const capacity = Math.max(1, Math.floor(opts.initialCapacity ?? DEFAULT_CAPACITY));
    this.oidLen = opts.oidLen;
    this.#capacity = capacity;
    this.#oids = new Uint8Array(capacity * opts.oidLen);
    this.#parentStart = new Uint32Array(capacity + 1);
    this.#parents = new Uint32Array(Math.ceil(capacity * PARENT_RATIO));
    this.#times = new Uint32Array(capacity);
    this.#authorIds = new Uint16Array(capacity);
    this.#flags = new Uint8Array(capacity);
    const keys: OidKeySource = {
      keyBytes: (): Uint8Array => this.#oids,
      keyOffset: (value: number): number => value * this.oidLen,
    };
    this.#index = new OidIndex(opts.oidLen, capacity, keys);
    this.#pendingIndex = new OidIndex(opts.oidLen);
  }

  get length(): number {
    return this.#length;
  }

  get bytes(): number {
    return (
      this.#oids.byteLength +
      this.#parentStart.byteLength +
      this.#parents.byteLength +
      this.#times.byteLength +
      this.#authorIds.byteLength +
      this.#flags.byteLength +
      this.#index.bytes +
      this.#pendingIndex.bytes
    );
  }

  indexOf(oid: Oid | Uint8Array): number {
    if (typeof oid === 'string') {
      if (oid.length !== this.oidLen * 2) return -1;
      return this.#index.find(oidToBytes(oid), 0);
    }
    if (oid.length !== this.oidLen) return -1;
    return this.#index.find(oid, 0);
  }

  oidAt(i: number): Oid {
    this.#checkRow(i);
    // Hex of oidLen stored bytes is a canonical lower-case object id.
    return hexOf(this.#oids, i * this.oidLen, this.oidLen) as Oid;
  }

  /** The packed OID bytes of row `i` (a view; do not modify). */
  oidBytesAt(i: number): Uint8Array {
    this.#checkRow(i);
    return this.#oids.subarray(i * this.oidLen, (i + 1) * this.oidLen);
  }

  parentsOf(i: number): Uint32Array {
    this.#checkRow(i);
    return this.#parents.subarray(u32(this.#parentStart, i), u32(this.#parentStart, i + 1));
  }

  parentOidAt(i: number, slot: number): Oid {
    this.#checkRow(i);
    const pos = u32(this.#parentStart, i) + slot;
    invariant(
      Number.isInteger(slot) && slot >= 0 && pos < u32(this.#parentStart, i + 1),
      `CommitGraphStore: row ${i} has no parent slot ${slot}`,
    );
    const row = u32(this.#parents, pos);
    if (row !== NO_ROW) return this.oidAt(row);
    const group = this.#slotGroup.get(pos);
    const oid = group === undefined ? undefined : this.#pendingOids[group];
    invariant(oid !== undefined, 'CommitGraphStore: pending slot without an OID');
    return oid;
  }

  authorAt(i: number): number {
    this.#checkRow(i);
    return this.#authorIds[i] ?? 0;
  }

  timeAt(i: number): number {
    this.#checkRow(i);
    return u32(this.#times, i);
  }

  subjectAt(i: number): string {
    this.#checkRow(i);
    return this.#subjects[i] ?? '';
  }

  isMergeAt(i: number): boolean {
    this.#checkRow(i);
    return (u16(this.#flags, i) & MERGE_FLAG) !== 0;
  }

  /** Distinct OIDs that loaded rows name as parents but that are not loaded themselves. */
  pendingParents(): readonly Oid[] {
    const out: Oid[] = [];
    for (let g = 0; g < this.#pendingGroups.length; g += 1) {
      const oid = this.#pendingOids[g];
      if (this.#pendingGroups[g] !== undefined && oid !== undefined) out.push(oid);
    }
    return out;
  }

  /**
   * Appends the batch's new commits after the existing rows (the next page of the walk).
   *
   * @returns the rows added, `[from, to)`; `from === to` when every commit was already loaded.
   */
  append(batch: ColumnarBatch): RowRange {
    checkBatch(batch, this.oidLen);
    const take = this.#newCommits(batch);
    const from = this.#length;
    this.#ensureCapacity(from + take.count, take.parents);
    let pos = u32(this.#parentStart, from);
    let row = from;
    for (const k of take.picked) {
      this.#writeRow(row, batch, k);
      this.#index.insert(this.#oids, row * this.oidLen, row);
      row += 1;
    }
    row = from;
    for (const k of take.picked) {
      pos = this.#linkParents(row, pos, batch, k);
      row += 1;
    }
    this.#length = row;
    this.#resolvePending(from, row);
    return { from, to: row };
  }

  /**
   * Inserts the batch's new commits before the existing rows (new commits on top after a
   * refresh, such as `log <newTips> ^<oldTips>`). Every existing row number moves down by the
   * number of rows added, so layouts over this store must be rebuilt (`invalidateFrom(0)`).
   *
   * @returns the rows added, `[0, to)`.
   */
  prepend(batch: ColumnarBatch): RowRange {
    checkBatch(batch, this.oidLen);
    const take = this.#newCommits(batch);
    const k = take.count;
    if (k === 0) return { from: 0, to: 0 };
    const n = this.#length;
    const oldParents = u32(this.#parentStart, n);
    this.#ensureCapacity(n + k, take.parents);
    const p = take.parents;
    const len = this.oidLen;
    // Shift every column down by k rows (and the parents column by p slots).
    this.#oids.copyWithin(k * len, 0, n * len);
    this.#times.copyWithin(k, 0, n);
    this.#authorIds.copyWithin(k, 0, n);
    this.#flags.copyWithin(k, 0, n);
    this.#parents.copyWithin(p, 0, oldParents);
    for (let s = p; s < p + oldParents; s += 1) {
      const v = u32(this.#parents, s);
      if (v !== NO_ROW) this.#parents[s] = v + k;
    }
    for (let i = n; i >= 0; i -= 1) this.#parentStart[i + k] = u32(this.#parentStart, i) + p;
    // No spread: a large k would exceed the engine's argument limit.
    this.#subjects = new Array<string>(k).fill('').concat(this.#subjects);
    this.#index.offsetValues(k);
    this.#shiftPendingSlots(p);
    this.#length = n + k;
    let row = 0;
    for (const c of take.picked) {
      this.#writeRow(row, batch, c);
      this.#index.insert(this.#oids, row * len, row);
      row += 1;
    }
    let pos = 0;
    row = 0;
    for (const c of take.picked) {
      pos = this.#linkParents(row, pos, batch, c);
      row += 1;
    }
    this.#resolvePending(0, k);
    return { from: 0, to: k };
  }

  #checkRow(i: number): void {
    invariant(Number.isInteger(i) && i >= 0 && i < this.#length, `graph row ${i} out of range`);
  }

  /** Batch positions of commits that are not loaded yet (first occurrence only). */
  #newCommits(batch: ColumnarBatch): { picked: number[]; count: number; parents: number } {
    const picked: number[] = [];
    let parents = 0;
    const seen = new OidIndex(this.oidLen, batch.count);
    for (let k = 0; k < batch.count; k += 1) {
      const at = k * this.oidLen;
      if (this.#index.find(batch.oids, at) >= 0 || seen.find(batch.oids, at) >= 0) continue;
      seen.insert(batch.oids, at, k);
      picked.push(k);
      const r = parentRange(batch, k);
      parents += r.to - r.from;
    }
    return { picked, count: picked.length, parents };
  }

  #writeRow(row: number, batch: ColumnarBatch, k: number): void {
    const len = this.oidLen;
    this.#oids.set(batch.oids.subarray(k * len, (k + 1) * len), row * len);
    this.#times[row] = clampTime(batch.authorTimes[k] ?? 0);
    const author = this.authors.intern(batch.authorNames[k] ?? '', batch.authorEmails[k] ?? '');
    if (author > 0xffff && this.#authorIds instanceof Uint16Array) {
      this.#authorIds = Uint32Array.from(this.#authorIds);
    }
    this.#authorIds[row] = author;
    this.#flags[row] = (batch.isMerge[k] ?? 0) !== 0 ? MERGE_FLAG : 0;
    this.#subjects[row] = batch.subjects[k] ?? '';
  }

  /** Writes the parent slots of `row` starting at `pos`; returns the next free slot. */
  #linkParents(row: number, pos: number, batch: ColumnarBatch, k: number): number {
    const len = this.oidLen;
    const range = parentRange(batch, k);
    this.#parentStart[row] = pos;
    for (let j = range.from; j < range.to; j += 1) {
      const at = j * len;
      const parent = this.#index.find(batch.parentOids, at);
      if (parent >= 0) {
        this.#parents[pos] = parent;
      } else {
        this.#parents[pos] = NO_ROW;
        this.#addPending(batch.parentOids, at, pos);
      }
      pos += 1;
    }
    this.#parentStart[row + 1] = pos;
    return pos;
  }

  #addPending(bytes: Uint8Array, at: number, slot: number): void {
    let group = this.#pendingIndex.find(bytes, at);
    let slots = group >= 0 ? this.#pendingGroups[group] : undefined;
    if (slots === undefined) {
      group = this.#pendingGroups.length;
      slots = [];
      this.#pendingGroups.push(slots);
      // Hex of oidLen raw bytes is a canonical object id.
      this.#pendingOids.push(hexOf(bytes, at, this.oidLen) as Oid);
      this.#pendingIndex.insert(bytes, at, group);
      this.#pendingLive += 1;
    }
    slots.push(slot);
    this.#slotGroup.set(slot, group);
  }

  /** Patches pending slots waiting for any of the rows `[from, to)`. */
  #resolvePending(from: number, to: number): void {
    if (this.#pendingLive === 0) return;
    for (let row = from; row < to; row += 1) {
      const group = this.#pendingIndex.find(this.#oids, row * this.oidLen);
      const slots = group >= 0 ? this.#pendingGroups[group] : undefined;
      if (slots === undefined) continue;
      for (const slot of slots) {
        this.#parents[slot] = row;
        this.#slotGroup.delete(slot);
      }
      this.#pendingGroups[group] = undefined;
      this.#pendingLive -= 1;
    }
    this.#compactPending();
  }

  /** Rebuilds the pending side table once most of its groups are resolved. */
  #compactPending(): void {
    const total = this.#pendingGroups.length;
    if (total < 64 || this.#pendingLive * 2 > total) return;
    const groups: number[][] = [];
    const oids: Oid[] = [];
    const index = new OidIndex(this.oidLen, this.#pendingLive);
    const slotGroup = new Map<number, number>();
    for (let g = 0; g < total; g += 1) {
      const slots = this.#pendingGroups[g];
      const oid = this.#pendingOids[g];
      if (slots === undefined || oid === undefined) continue;
      const id = groups.length;
      groups.push(slots);
      oids.push(oid);
      index.insert(oidToBytes(oid), 0, id);
      for (const s of slots) slotGroup.set(s, id);
    }
    this.#pendingGroups = groups;
    this.#pendingOids = oids;
    this.#pendingIndex = index;
    this.#slotGroup = slotGroup;
  }

  #shiftPendingSlots(delta: number): void {
    if (delta === 0 || this.#slotGroup.size === 0) return;
    const shifted = new Map<number, number>();
    for (const [slot, group] of this.#slotGroup) shifted.set(slot + delta, group);
    this.#slotGroup = shifted;
    for (const slots of this.#pendingGroups) {
      if (slots === undefined) continue;
      for (let i = 0; i < slots.length; i += 1) slots[i] = (slots[i] ?? 0) + delta;
    }
  }

  /** Makes room for `rows` rows and `extraParents` more parent slots. */
  #ensureCapacity(rows: number, extraParents: number): void {
    if (rows > this.#capacity) {
      const cap = Math.max(rows, Math.ceil(this.#capacity * 1.5));
      const oids = new Uint8Array(cap * this.oidLen);
      oids.set(this.#oids);
      this.#oids = oids;
      this.#parentStart = grownU32(this.#parentStart, cap + 1);
      this.#times = grownU32(this.#times, cap);
      this.#authorIds =
        this.#authorIds instanceof Uint16Array
          ? grownU16(this.#authorIds, cap)
          : grownU32(this.#authorIds, cap);
      this.#flags = grownU8(this.#flags, cap);
      this.#capacity = cap;
    }
    const needed = u32(this.#parentStart, this.#length) + extraParents;
    if (needed > this.#parents.length) {
      this.#parents = grownU32(
        this.#parents,
        Math.max(needed, Math.ceil(this.#parents.length * 1.5)),
      );
    }
  }
}
