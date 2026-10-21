/** An `HttpClientPort` that answers from a script, for client-level tests. */
import {
  AppError,
  err,
  ok,
  abortReason,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

export type Step =
  | { status: number; headers?: Record<string, string>; body?: string | Uint8Array }
  | { error: 'Io' | 'Timeout' | 'Cancelled' }
  | ((req: HttpRequest) => Step);

const enc = new TextEncoder();

export class ScriptedHttp implements HttpClientPort {
  readonly requests: HttpRequest[] = [];
  readonly options: (CallOptions | undefined)[] = [];
  readonly #steps: Step[];
  constructor(
    steps: Step[],
    private readonly fallback?: Step,
  ) {
    this.#steps = [...steps];
  }

  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    this.requests.push(req);
    this.options.push(o);
    if (o?.signal?.aborted === true) return err(abortReason(o.signal));
    const next = this.#steps.shift() ?? this.fallback;
    if (next === undefined) throw new Error(`unscripted request ${req.method} ${req.url}`);
    const step: Exclude<Step, (req: HttpRequest) => Step> =
      typeof next === 'function' ? resolve(next(req), req) : next;
    if ('error' in step) {
      return err(
        step.error === 'Io'
          ? AppError.create({
              code: 'Io',
              message: { key: 't', fallback: 'network down' },
              retryable: true,
            })
          : step.error === 'Timeout'
            ? AppError.timeout(1)
            : AppError.cancelled(),
      );
    }
    const body =
      typeof step.body === 'string' ? enc.encode(step.body) : (step.body ?? new Uint8Array(0));
    return ok({ status: step.status, headers: { ...step.headers }, body, url: req.url });
  }
}

function resolve(step: Step, req: HttpRequest): Exclude<Step, (req: HttpRequest) => Step> {
  return typeof step === 'function' ? resolve(step(req), req) : step;
}

export const json = (
  status: number,
  body: unknown,
  headers: Record<string, string> = {},
): Step => ({
  status,
  headers: { 'content-type': 'application/json', ...headers },
  body: JSON.stringify(body),
});
