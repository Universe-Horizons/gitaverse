/**
 * Property: an envelope survives encode/decode through every transport (in-process with clone,
 * MessagePort over a worker_threads MessageChannel, the JSON codec), including typed arrays,
 * nested error DTOs and unicode.
 */
import { MessageChannel } from 'node:worker_threads';

import * as fc from 'fast-check';
import { afterAll, describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import { flush } from '../__fixtures__/harness.js';
import { dto } from '../dto.js';
import { isEnvelope, type Envelope, type Transport } from '../envelope.js';
import { envelopeFromJson, envelopeToJson } from '../wire-json.js';

import { InProcessTransport } from './in-process.js';
import { MessagePortTransport } from './message-port.js';

const typedArray = fc.oneof(
  fc.uint8Array({ maxLength: 64 }),
  fc.int8Array({ maxLength: 16 }),
  fc.uint16Array({ maxLength: 16 }),
  fc.int16Array({ maxLength: 16 }),
  fc.uint32Array({ maxLength: 16 }),
  fc.int32Array({ maxLength: 16 }),
  fc.float32Array({ maxLength: 16 }),
  fc.float64Array({ maxLength: 16 }),
  fc.bigInt64Array({ maxLength: 4 }),
  fc.bigUint64Array({ maxLength: 4 }),
);

const text = fc.oneof(fc.string(), fc.string({ unit: 'binary' }), fc.string({ unit: 'grapheme' }));

/** Serialisable payload values: JSON-like data plus typed arrays and odd numbers. */
const payload: fc.Arbitrary<unknown> = fc.letrec((tie) => ({
  value: fc.oneof(
    { depthSize: 'small' },
    text,
    fc.double(),
    fc.integer(),
    fc.boolean(),
    fc.constant(null),
    typedArray,
    fc.array(tie('value'), { maxLength: 4 }),
    fc.dictionary(text, tie('value'), { maxKeys: 4 }),
  ),
})).value;

const errorCodes = ['Conflict', 'GitFailed', 'NotFound', 'Cancelled', 'Internal'] as const;

const errorDto = fc
  .record({
    code: fc.constantFrom(...errorCodes),
    key: fc.string({ minLength: 1 }),
    fallback: text,
    stderr: text,
    nested: fc.option(fc.constantFrom(...errorCodes), { nil: undefined }),
  })
  .map(({ code, key, fallback, stderr, nested }) =>
    dto.error(
      AppError.create({
        code,
        message: { key, fallback },
        details: {
          stderrTail: stderr,
          exitCode: 128,
          ...(nested === undefined
            ? {}
            : {
                inner: AppError.create({
                  code: nested,
                  message: { key: 'inner', fallback: stderr },
                }),
              }),
        },
      }),
    ),
  );

const id = fc.string({ minLength: 1, maxLength: 32 });

const envelope: fc.Arbitrary<Envelope> = fc.oneof(
  fc.record({
    kind: fc.constant('request' as const),
    id,
    method: fc.string({ minLength: 1, maxLength: 40 }),
    params: payload,
  }),
  fc.record({
    kind: fc.constant('response' as const),
    id: fc.string({ maxLength: 32 }),
    result: payload,
  }),
  fc.record({
    kind: fc.constant('error' as const),
    id: fc.string({ maxLength: 32 }),
    error: errorDto,
  }),
  fc.record({
    kind: fc.constant('event' as const),
    event: fc.string({ minLength: 1, maxLength: 40 }),
    payload,
  }),
  fc.record({ kind: fc.constant('cancel' as const), id }),
);

/** Sends `frame` on `from` and returns what `to` receives. */
async function through(from: Transport, to: Transport, frame: Envelope, wait: () => Promise<void>) {
  const got: Envelope[] = [];
  const sub = to.onMessage((f) => got.push(f));
  from.send(frame);
  for (let i = 0; i < 50 && got.length === 0; i++) await wait();
  sub.release();
  return got;
}

const channel = new MessageChannel();
const portA = new MessagePortTransport(channel.port1);
const portB = new MessagePortTransport(channel.port2);
afterAll(() => {
  portA.close();
});

describe('envelope round-trip', () => {
  it('every generated envelope is well formed', () => {
    fc.assert(fc.property(envelope, (e) => isEnvelope(e)));
  });

  it('InProcess (structured clone) preserves the envelope', async () => {
    await fc.assert(
      fc.asyncProperty(envelope, async (e) => {
        const [a, b] = InProcessTransport.pair({ clone: true });
        const got = await through(a, b, e, () => flush(1));
        a.close();
        expect(got).toEqual([e]);
      }),
    );
  });

  it('InProcess (by reference) delivers the same frame', async () => {
    await fc.assert(
      fc.asyncProperty(envelope, async (e) => {
        const [a, b] = InProcessTransport.pair();
        const got = await through(b, a, e, () => flush(1));
        a.close();
        expect(got[0]).toBe(e);
      }),
    );
  });

  it('MessagePort (worker_threads MessageChannel) preserves the envelope', async () => {
    await fc.assert(
      fc.asyncProperty(envelope, async (e) => {
        const got = await through(portA, portB, e, () => new Promise((r) => setImmediate(r)));
        expect(got).toEqual([e]);
      }),
      { numRuns: 60 },
    );
  });

  it('the JSON codec preserves the envelope (typed arrays as base64)', () => {
    fc.assert(
      fc.property(envelope, (e) => {
        const decoded = envelopeFromJson(envelopeToJson(e));
        expect(decoded.ok).toBe(true);
        if (decoded.ok) expect(decoded.value).toEqual(e);
      }),
    );
  });
});
