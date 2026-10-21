/** An `HttpClientPort` over undici (test only): runs against a `MockAgent` or the real network. */
import { Buffer } from 'node:buffer';

import { request, type Dispatcher } from 'undici';

import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

/** Reads `aborted` through a call so TypeScript does not narrow it from an earlier check. */
const isAborted = (s: AbortSignal): boolean => s.aborted;

const fail = (code: 'Io' | 'InvalidArgument', fallback: string, retryable?: boolean) =>
  err(
    AppError.create({
      code,
      message: { key: `test.http.${code}`, fallback },
      ...(retryable === undefined ? {} : { retryable }),
    }),
  );

export function undiciHttpClient(dispatcher: Dispatcher): HttpClientPort {
  return {
    async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
      if (o?.signal?.aborted === true) return err(abortReason(o.signal));
      try {
        new URL(req.url);
      } catch {
        return fail('InvalidArgument', 'bad url');
      }
      const headers: Record<string, string> = {};
      for (const [k, v] of Object.entries(req.headers ?? {})) headers[k] = String(v);
      const timeout = new AbortController();
      const timer =
        o?.timeoutMs === undefined
          ? undefined
          : setTimeout(() => {
              timeout.abort();
            }, o.timeoutMs);
      const onAbort = (): void => {
        timeout.abort();
      };
      o?.signal?.addEventListener('abort', onAbort, { once: true });
      try {
        const res = await request(req.url, {
          method: req.method,
          headers,
          ...(req.body === undefined ? {} : { body: req.body as string }),
          dispatcher,
          maxRedirections: 0,
          signal: timeout.signal,
        });
        const chunks: Buffer[] = [];
        let size = 0;
        for await (const chunk of res.body) {
          const b = chunk as Buffer;
          size += b.length;
          if (req.maxResponseBytes !== undefined && size > req.maxResponseBytes) {
            res.body.destroy();
            return fail('Io', 'response too large', false);
          }
          chunks.push(b);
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
      } catch (e: unknown) {
        if (o?.signal !== undefined && isAborted(o.signal)) return err(abortReason(o.signal));
        if (timeout.signal.aborted) return err(AppError.timeout(o?.timeoutMs ?? 0));
        const code = (e as { code?: string }).code ?? '';
        return fail('Io', `network: ${code || String(e)}`, true);
      } finally {
        if (timer !== undefined) clearTimeout(timer);
        o?.signal?.removeEventListener('abort', onAbort);
      }
    },
  };
}
