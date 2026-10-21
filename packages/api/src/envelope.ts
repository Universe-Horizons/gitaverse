/**
 * The envelope: the one frame shape every transport carries (requests, responses, errors,
 * events and cancellations).
 */
import { z } from 'zod';

import type { Priority, Release } from '@git-averse/kernel';

import { errorDtoSchema, type ErrorDto } from './schemas/common.js';

/** Per-request metadata (additive to the plan's envelope sketch). */
export interface RequestMeta {
  /** Joins the request's log records; defaults to `<connection>:<id>`. */
  readonly correlationId?: string;
  /** Scheduling priority handed to the services (default `interactive`). */
  readonly priority?: Priority;
  /** Server-side deadline in milliseconds; exceeding it answers `Timeout`. */
  readonly timeoutMs?: number;
}

/** A frame on a transport. Request ids are chosen by the client, unique per connection. */
export type Envelope =
  | {
      readonly kind: 'request';
      readonly id: string;
      readonly method: string;
      readonly params: unknown;
      readonly meta?: RequestMeta;
    }
  | { readonly kind: 'response'; readonly id: string; readonly result: unknown }
  | { readonly kind: 'error'; readonly id: string; readonly error: ErrorDto }
  | { readonly kind: 'event'; readonly event: string; readonly payload: unknown }
  | { readonly kind: 'cancel'; readonly id: string };

/** `kind` of an {@link Envelope}. */
export type EnvelopeKind = Envelope['kind'];

const idSchema = z.string().max(256);

const metaSchema = z
  .object({
    correlationId: z.string().min(1).max(256).optional(),
    priority: z.enum(['interactive', 'visible', 'background', 'maintenance']).optional(),
    timeoutMs: z.number().int().positive().max(2_147_483_647).optional(),
  })
  .strict();

/** Structural schema of an envelope (payloads are validated by the method/event schemas). */
export const envelopeSchema = z.discriminatedUnion('kind', [
  z.object({
    kind: z.literal('request'),
    id: idSchema.min(1),
    method: z.string().min(1).max(256),
    params: z.unknown(),
    meta: metaSchema.optional(),
  }),
  z.object({ kind: z.literal('response'), id: idSchema, result: z.unknown() }),
  z.object({ kind: z.literal('error'), id: idSchema, error: errorDtoSchema }),
  z.object({ kind: z.literal('event'), event: z.string().min(1).max(256), payload: z.unknown() }),
  z.object({ kind: z.literal('cancel'), id: idSchema.min(1) }),
]);

/**
 * Checks that `value` is a well-formed envelope. Payloads are not inspected here; the server
 * validates request parameters against the method's schema.
 */
export function isEnvelope(value: unknown): value is Envelope {
  return envelopeSchema.safeParse(value).success;
}

/**
 * A bidirectional frame channel. `send` never blocks and drops frames after `close`;
 * `onMessage` listeners get frames from the peer in order.
 */
export interface Transport {
  send(frame: Envelope): void;
  onMessage(fn: (frame: Envelope) => void): Release;
  close(): void;
  /**
   * Runs `fn` once when the channel closes, from either side (additive). Optional so that
   * minimal transports still fit; the server and client use it when present.
   */
  onClose?(fn: () => void): Release;
}

/** The client's end of a transport. */
export type ClientTransport = Transport;
/** The server's end of a transport. */
export type ServerTransport = Transport;
