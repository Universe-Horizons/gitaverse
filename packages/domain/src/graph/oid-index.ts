import { invariant } from '@git-averse/kernel';

import { nextPow2, u32 } from './typed.js';

/**
 * Where an {@link OidIndex} reads the key bytes of an entry it already holds.
 *
 * {@link CommitGraphStore} passes its packed OID column, so the index costs only its slot table
 * (no second copy of the OIDs). The buffer may be replaced when the owner grows it; the index
 * asks for it on every lookup.
 */
export interface OidKeySource {
  /** The owner's current key buffer. */
  keyBytes(): Uint8Array;
  /** Byte offset of the key of the entry whose value is `value`. */
  keyOffset(value: number): number;
}

/** Runtime check for callers outside the type system (the type already says 20 | 32). */
const validOidLens: readonly number[] = [20, 32];
const EMPTY = 0;
const MIN_SLOTS = 16;
/** Grow when more than 4/5 of the slots are used (linear probing stays short below that). */
const MAX_LOAD_NUM = 4;
const MAX_LOAD_DEN = 5;
/** Values are stored as `value + 1` so 0 can mark an empty slot. */
const MAX_VALUE = 0xfffffffe;

function readU32(bytes: Uint8Array, at: number): number {
  return (
    ((bytes[at] ?? 0) |
      ((bytes[at + 1] ?? 0) << 8) |
      ((bytes[at + 2] ?? 0) << 16) |
      ((bytes[at + 3] ?? 0) << 24)) >>>
    0
  );
}

/**
 * Hash of an object id. OIDs are uniformly distributed, but a hostile repository can craft many
 * commits sharing a short prefix, so 8 bytes are mixed (murmur3 finaliser) instead of using the
 * first word alone.
 */
function hashKey(bytes: Uint8Array, offset: number): number {
  let h = readU32(bytes, offset) ^ Math.imul(readU32(bytes, offset + 4), 0x9e3779b1);
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35);
  h ^= h >>> 16;
  return h >>> 0;
}

/**
 * Open-addressing hash index from packed object ids (20 or 32 raw bytes) to `uint32` values,
 * typically row numbers (linear probing, power-of-two table, load factor <= 0.8).
 *
 * Two modes:
 * - **standalone** (no key source): the index keeps its own packed copy of every inserted key;
 * - **borrowed keys** (`keys` given): the value of an entry identifies its key in the owner's
 *   buffer (`keys.keyOffset(value)`), so the owner must write the key bytes before inserting
 *   and must keep them in place (or call {@link offsetValues} after moving rows).
 *
 * Lookups allocate nothing. There is no deletion; owners rebuild instead.
 */
export class OidIndex {
  readonly #oidLen: 20 | 32;
  readonly #keys: OidKeySource | undefined;
  #slots: Uint32Array;
  #mask: number;
  #size = 0;
  /** Standalone mode: packed keys and their values, by entry number. */
  #ownKeys: Uint8Array;
  #ownValues: Uint32Array;

  /**
   * @param oidLen  key length in bytes: 20 (sha1) or 32 (sha256).
   * @param capacity expected number of entries; the table is sized so that this many fit
   *   without growing.
   * @param keys    borrow keys from the owner instead of copying them (see the class docs).
   */
  constructor(oidLen: 20 | 32, capacity = 0, keys?: OidKeySource) {
    invariant(validOidLens.includes(oidLen), 'OidIndex: oidLen must be 20 or 32');
    invariant(Number.isInteger(capacity) && capacity >= 0, 'OidIndex: bad capacity');
    this.#oidLen = oidLen;
    this.#keys = keys;
    const slots = nextPow2(Math.ceil((capacity * MAX_LOAD_DEN) / MAX_LOAD_NUM) + 1, MIN_SLOTS);
    this.#slots = new Uint32Array(slots);
    this.#mask = slots - 1;
    const own = keys === undefined ? Math.max(capacity, 8) : 0;
    this.#ownKeys = new Uint8Array(own * oidLen);
    this.#ownValues = new Uint32Array(own);
  }

  /** Number of distinct keys. */
  get size(): number {
    return this.#size;
  }

  /** Bytes held by the slot table (and, in standalone mode, the key and value copies). */
  get bytes(): number {
    return this.#slots.byteLength + this.#ownKeys.byteLength + this.#ownValues.byteLength;
  }

  /** Number of slots in the table (a power of two); exposed for growth tests and stats. */
  get slotCount(): number {
    return this.#slots.length;
  }

  /**
   * Maps the key at `bytes[offset .. offset + oidLen)` to `index`. Inserting a key that is
   * already present replaces its value.
   */
  insert(bytes: Uint8Array, offset: number, index: number): void {
    invariant(
      Number.isInteger(index) && index >= 0 && index <= MAX_VALUE,
      'OidIndex: value out of range',
    );
    invariant(offset >= 0 && offset + this.#oidLen <= bytes.length, 'OidIndex: key out of bounds');
    if ((this.#size + 1) * MAX_LOAD_DEN > this.#slots.length * MAX_LOAD_NUM) this.#grow();
    const slot = this.#probe(bytes, offset);
    const existing = u32(this.#slots, slot);
    if (existing !== EMPTY) {
      if (this.#keys === undefined) this.#ownValues[existing - 1] = index;
      else this.#slots[slot] = index + 1;
      return;
    }
    if (this.#keys === undefined) {
      const entry = this.#size;
      if (entry >= this.#ownValues.length) this.#growOwn();
      this.#ownKeys.set(bytes.subarray(offset, offset + this.#oidLen), entry * this.#oidLen);
      this.#ownValues[entry] = index;
      this.#slots[slot] = entry + 1;
    } else {
      this.#slots[slot] = index + 1;
    }
    this.#size += 1;
  }

  /** The value of the key at `bytes[offset ..]`, or -1 when absent. */
  find(bytes: Uint8Array, offset: number): number {
    if (offset < 0 || offset + this.#oidLen > bytes.length) return -1;
    const entry = u32(this.#slots, this.#probe(bytes, offset));
    if (entry === EMPTY) return -1;
    return this.#keys === undefined ? u32(this.#ownValues, entry - 1) : entry - 1;
  }

  /**
   * Adds `delta` to every stored value (used by the store after shifting its rows on
   * `prepend`). In borrowed-key mode the owner must already have moved the keys accordingly.
   */
  offsetValues(delta: number): void {
    if (delta === 0) return;
    if (this.#keys === undefined) {
      for (let e = 0; e < this.#size; e += 1) {
        this.#ownValues[e] = u32(this.#ownValues, e) + delta;
      }
      return;
    }
    const slots = this.#slots;
    for (let s = 0; s < slots.length; s += 1) {
      const v = u32(slots, s);
      if (v !== EMPTY) slots[s] = v + delta;
    }
  }

  /** Slot holding the key, or the empty slot where it would be inserted. */
  #probe(bytes: Uint8Array, offset: number): number {
    const slots = this.#slots;
    const mask = this.#mask;
    let s = hashKey(bytes, offset) & mask;
    for (;;) {
      const entry = u32(slots, s);
      if (entry === EMPTY || this.#keyEquals(entry, bytes, offset)) return s;
      s = (s + 1) & mask;
    }
  }

  #keyBytes(): Uint8Array {
    return this.#keys === undefined ? this.#ownKeys : this.#keys.keyBytes();
  }

  #keyOffsetOf(entry: number): number {
    return this.#keys === undefined ? (entry - 1) * this.#oidLen : this.#keys.keyOffset(entry - 1);
  }

  #keyEquals(entry: number, bytes: Uint8Array, offset: number): boolean {
    const keyBytes = this.#keyBytes();
    const at = this.#keyOffsetOf(entry);
    for (let i = 0; i < this.#oidLen; i += 1) {
      if (keyBytes[at + i] !== bytes[offset + i]) return false;
    }
    return true;
  }

  #grow(): void {
    const old = this.#slots;
    const slots = new Uint32Array(old.length * 2);
    const mask = slots.length - 1;
    for (let s = 0; s < old.length; s += 1) {
      const entry = u32(old, s);
      if (entry === EMPTY) continue;
      let t = hashKey(this.#keyBytes(), this.#keyOffsetOf(entry)) & mask;
      while (u32(slots, t) !== EMPTY) t = (t + 1) & mask;
      slots[t] = entry;
    }
    this.#slots = slots;
    this.#mask = mask;
  }

  #growOwn(): void {
    const cap = Math.max(8, this.#ownValues.length * 2);
    const keys = new Uint8Array(cap * this.#oidLen);
    keys.set(this.#ownKeys);
    const values = new Uint32Array(cap);
    values.set(this.#ownValues);
    this.#ownKeys = keys;
    this.#ownValues = values;
  }
}
