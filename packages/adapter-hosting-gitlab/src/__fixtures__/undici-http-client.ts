/** An `HttpClientPort` over undici (test fixture: hosting adapters may not import adapter-node). */
import { Buffer } from 'node:buffer';

import type { Dispatcher } from 'undici';
import { request } from 'undici';

import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

const io = (message: string, retryable: boolean): AppError =>
  AppError.create({ code: 'Io', message: { key: 'test.http', fallback: message }, retryable });

export class UndiciHttpClient implements HttpClientPort {
  readonly #dispatcher: Dispatcher;
  /** Every request as the server saw it. */
  readonly seen: { method: string; url: string; headers: Record<string, string> }[] = [];

  constructor(dispatcher: Dispatcher) {
    this.#dispatcher = dispatcher;
  }

  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k.toLowerCase()] = String(v);
    this.seen.push({ method: req.method, url: req.url, headers });
    try {
      const res = await request(req.url, {
        method: req.method,
        headers,
        ...(req.body === undefined ? {} : { body: req.body }),
        dispatcher: this.#dispatcher,
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        // Redirects are not followed unless the request asks for it (undici default: none).
      });
      const chunks: Buffer[] = [];
      let size = 0;
      for await (const chunk of res.body) {
        const buf = chunk as Buffer; // undici yields Buffers
        size += buf.length;
        if (req.maxResponseBytes !== undefined && size > req.maxResponseBytes) {
          res.body.destroy();
          return err(io('response too large', false));
        }
        chunks.push(buf);
      }
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(res.headers)) {
        if (v !== undefined) out[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : v;
      }
      return ok({
        status: res.statusCode,
        headers: out,
        body: new Uint8Array(Buffer.concat(chunks)),
        url: req.url,
      });
    } catch (e) {
      const signal = o?.signal;
      if (
        signal !== undefined &&
        (e === signal.reason || (e instanceof Error && e.name === 'AbortError'))
      ) {
        return err(abortReason(signal));
      }
      return err(io(e instanceof Error ? e.message : 'network failure', true));
    }
  }
}
