/** `CommandRegistry`: the handlers the executor can run (Registry pattern). */
import { invariant, type Release } from '@git-averse/kernel';

import type { CommandDescriptor, CommandHandler, CommandKind } from './types.js';

/**
 * Maps command kinds to handlers. One handler per kind; registering a second one for the same
 * kind is a defect (it throws). `list()` is sorted by kind for stable palettes.
 */
export class CommandRegistry {
  readonly #handlers = new Map<string, CommandHandler>();

  /**
   * Registers `h`; the returned `Release` unregisters it (idempotent, and a no-op when another
   * handler has replaced it since).
   */
  register<K extends CommandKind, R>(h: CommandHandler<K, R>): Release {
    invariant(!this.#handlers.has(h.type), `a handler for ${h.type} is already registered`);
    // Handler methods are declared with method syntax (bivariant parameters), so a handler of
    // one kind is usable where the executor passes that kind's validated params.
    const stored = h as unknown as CommandHandler;
    this.#handlers.set(h.type, stored);
    let released = false;
    return {
      release: () => {
        if (released) return;
        released = true;
        if (this.#handlers.get(h.type) === stored) this.#handlers.delete(h.type);
      },
    };
  }

  /** The handler of `type`, or `undefined`. */
  get(type: string): CommandHandler | undefined {
    return this.#handlers.get(type);
  }

  /** Descriptors of every registered handler, sorted by kind. */
  list(): readonly CommandDescriptor[] {
    return [...this.#handlers.values()]
      .map((h) => ({
        type: h.type,
        kind: h.kind,
        undoable: h.undoable,
        cancellable: h.cancellable,
      }))
      .sort((a, b) => (a.type < b.type ? -1 : a.type > b.type ? 1 : 0));
  }
}
