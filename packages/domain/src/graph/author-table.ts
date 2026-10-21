import { invariant } from '@git-averse/kernel';

import type { Identity } from '../model/index.js';

/**
 * Interned author identities (Flyweight): each distinct `(name, email)` pair is stored once and
 * referred to by a dense integer id, so the graph store keeps one small number per commit.
 *
 * Ids are assigned in first-seen order starting at 0 and never change. Names and e-mails are
 * compared exactly (git's `%aN`/`%aE` already applied `.mailmap`).
 */
export class AuthorTable {
  readonly #ids = new Map<string, number>();
  readonly #identities: Identity[] = [];

  /** Number of distinct identities. */
  get size(): number {
    return this.#identities.length;
  }

  /** The id of `(name, email)`, adding it on first sight. */
  intern(name: string, email: string): number {
    // Length-prefixed, so no (name, email) split of the same characters can collide.
    const key = `${name.length}:${name}${email}`;
    const known = this.#ids.get(key);
    if (known !== undefined) return known;
    const id = this.#identities.length;
    this.#identities.push(Object.freeze({ name, email }));
    this.#ids.set(key, id);
    return id;
  }

  /**
   * The identity with id `id` (the same frozen object on every call).
   *
   * Passing an id this table did not hand out is a defect (invariant failure).
   */
  get(id: number): Identity {
    const identity = this.#identities[id];
    invariant(identity !== undefined, `AuthorTable: unknown author id ${id}`);
    return identity;
  }
}
