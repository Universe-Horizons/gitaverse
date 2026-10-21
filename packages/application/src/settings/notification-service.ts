/**
 * `NotificationService`: the policy in front of toasts and desktop notifications (F-146):
 * severity filter, muted sources, de-duplication of repeats and routing per severity. It only
 * decides; hosts render what `notification.delivered` announces. There are no marketing or
 * promotional notifications by design.
 */
import { EventBus, redact, type Logger, type Message } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import {
  notificationSeverities,
  type NotificationRoute,
  type NotificationSeverity,
} from './settings-model.js';
import type { SettingsService } from './settings-service.js';

/** A notification request. */
export interface Notification {
  readonly severity: NotificationSeverity;
  /** Who raised it (`remote.push`, `hosting`), used for muting and routing diagnostics. */
  readonly source: string;
  readonly title?: Message;
  readonly message: Message;
  /** Notifications with the same key are duplicates; defaults to severity, source and message. */
  readonly dedupeKey?: string;
  /** Opaque, serialisable data for the host (for instance a repository path). */
  readonly data?: Readonly<Record<string, unknown>>;
}

/** Where on screen toasts appear (`ui.notificationPosition`). */
export type NotificationPosition = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';

/** A notification the host should show. */
export interface DeliveredNotification {
  readonly id: number;
  readonly notification: Notification;
  readonly route: Exclude<NotificationRoute, 'none'>;
  readonly position: NotificationPosition;
  readonly at: number;
  /** How many equal notifications were suppressed just before this one. */
  readonly suppressedRepeats: number;
}

/** Why a notification was not delivered. */
export type SuppressionReason =
  'disabled' | 'below-minimum' | 'muted-source' | 'duplicate' | 'route-none';

/** Events of {@link NotificationService}. */
export interface NotificationEvents {
  'notification.delivered': DeliveredNotification;
  'notification.suppressed': {
    readonly reason: SuppressionReason;
    readonly notification: Notification;
    /** Duplicates counted so far in the current window (for `duplicate`). */
    readonly repeats: number;
  };
}

/** Distinct de-duplication keys remembered at once. */
export const MAX_TRACKED_NOTIFICATIONS = 500;

interface Seen {
  firstAt: number;
  repeats: number;
}

const rank = (s: NotificationSeverity): number => notificationSeverities.indexOf(s);

/** Applies the notification policy from the settings. */
export class NotificationService {
  /** Delivered and suppressed notifications. */
  readonly events = new EventBus<NotificationEvents>();

  readonly #settings: SettingsService;
  readonly #clock: ClockPort;
  readonly #log: Logger;
  readonly #seen = new Map<string, Seen>();
  #nextId = 1;

  constructor(deps: {
    readonly settings: SettingsService;
    readonly clock: ClockPort;
    readonly logger: Logger;
  }) {
    this.#settings = deps.settings;
    this.#clock = deps.clock;
    this.#log = deps.logger.child({ module: 'notifications' });
  }

  /**
   * Applies the policy to `n`. Never throws and never blocks; secrets that slipped into
   * message parameters or data are redacted before listeners see them.
   *
   * - disabled, below `notifications.minSeverity`, or from a muted source: suppressed;
   * - an equal notification inside `notifications.dedupeWindowMs`: suppressed and counted;
   * - route `none` for its severity: suppressed;
   * - otherwise `notification.delivered` fires with the route and position.
   */
  notify(n: Notification): void {
    try {
      this.#apply(clean(n));
    } catch (e: unknown) {
      // A throwing listener is a defect in the listener; policy state stays consistent.
      this.#log.error('notification listener threw', { error: String(e) });
    }
  }

  /** Forgets de-duplication state (e.g. when the user dismisses all notifications). */
  reset(): void {
    this.#seen.clear();
  }

  #apply(n: Notification): void {
    const s = this.#settings;
    const suppress = (reason: SuppressionReason, repeats = 0): void => {
      this.events.emit('notification.suppressed', { reason, notification: n, repeats });
    };
    if (!s.get('notifications.enabled')) {
      suppress('disabled');
      return;
    }
    if (rank(n.severity) < rank(s.get('notifications.minSeverity'))) {
      suppress('below-minimum');
      return;
    }
    if (s.get('notifications.mutedSources').includes(n.source)) {
      suppress('muted-source');
      return;
    }

    const now = this.#clock.now();
    const window = s.get('notifications.dedupeWindowMs');
    let suppressedRepeats = 0;
    if (window > 0) {
      const key = n.dedupeKey ?? defaultKey(n);
      this.#prune(now, window);
      const prior = this.#seen.get(key);
      if (prior !== undefined && now - prior.firstAt < window) {
        prior.repeats++;
        suppress('duplicate', prior.repeats);
        return;
      }
      suppressedRepeats = prior?.repeats ?? 0;
      this.#seen.delete(key);
      this.#seen.set(key, { firstAt: now, repeats: 0 });
      if (this.#seen.size > MAX_TRACKED_NOTIFICATIONS) {
        const oldest = this.#seen.keys().next();
        if (oldest.done !== true) this.#seen.delete(oldest.value);
      }
    }
    const route = s.get('notifications.routes')[n.severity];
    if (route === 'none') {
      suppress('route-none');
      return;
    }
    this.events.emit('notification.delivered', {
      id: this.#nextId++,
      notification: n,
      route,
      position: s.get('ui.notificationPosition'),
      at: now,
      suppressedRepeats,
    });
  }

  #prune(now: number, window: number): void {
    for (const [key, v] of this.#seen) {
      if (now - v.firstAt >= window) {
        if (v.repeats === 0 || this.#seen.size > MAX_TRACKED_NOTIFICATIONS / 2)
          this.#seen.delete(key);
      }
    }
  }
}

function defaultKey(n: Notification): string {
  return JSON.stringify([
    n.severity,
    n.source,
    n.message.key,
    n.message.fallback,
    n.message.params ?? null,
  ]);
}

function clean(n: Notification): Notification {
  // redact() returns structurally identical plain data with credentials masked.
  return redact(n) as Notification;
}
