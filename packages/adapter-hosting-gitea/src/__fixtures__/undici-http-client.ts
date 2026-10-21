/**
 * A test-only `HttpClientPort` over undici (hosting adapters may not import adapter-node). With a
 * `MockAgent` as dispatcher it serves recorded HTTP; with none it talks to a local server.
 */
import { Agent, request, type Dispatcher } from 'undici';

import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

export class UndiciHttpClient implements HttpClientPort {
  readonly #dispatcher: Dispatcher;
  readonly seen: HttpRequest[] = [];

  constructor(dispatcher?: Dispatcher) {
    this.#dispatcher = dispatcher ?? new Agent();
  }

  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    this.seen.push(req);
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k.toLowerCase()] = v;
    try {
      const res = await request(req.url, {
        method: req.method,
        headers,
        ...(req.body === undefined ? {} : { body: req.body }),
        dispatcher: this.#dispatcher,
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        ...(o?.timeoutMs === undefined
          ? {}
          : { headersTimeout: o.timeoutMs, bodyTimeout: o.timeoutMs }),
        maxRedirections: 0,
      });
      const body = new Uint8Array(await res.body.arrayBuffer());
      if (req.maxResponseBytes !== undefined && body.length > req.maxResponseBytes)
        return err(
          AppError.create({ code: 'Io', message: { key: 'test.tooLarge', fallback: 'too large' } }),
        );
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(res.headers)) {
        if (v === undefined) continue;
        out[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : v;
      }
      return ok({ status: res.statusCode, headers: out, body, url: req.url });
    } catch (e) {
      if (o?.signal !== undefined && isAborted(o.signal)) return err(abortReason(o.signal));
      const name = e instanceof Error ? e.name : '';
      if (name === 'HeadersTimeoutError' || name === 'BodyTimeoutError')
        return err(AppError.timeout(o?.timeoutMs ?? 0));
      return err(
        AppError.create({
          code: 'Io',
          message: { key: 'test.network', fallback: 'network failure: {name}', params: { name } },
          retryable: true,
        }),
      );
    }
  }
}
