# gitaverse-adapter-claude parity

Rust-only (no TypeScript package): `LanguageModelPort` over the Anthropic Messages API for "Analyse with Claude" (step S3 of the change-analysis plan, ADR-0007). Raw HTTP through the host's `HttpClientPort`, because Rust has no official SDK. It has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `constants` | `API_BASE`, `API_VERSION` (`2026-10-21`), `FALLBACK_BETA`, `DEFAULT_MODEL` (`claude-opus-5-5`), the endpoints, timeout (600 s), body cap (4 MiB), attempts (4), backoff bounds, `max_tokens_for` (8k/16k/24k/32k/32k by effort) | `src/constants.rs` |
| `wire::messages_body`, `count_tokens_body` | the request bodies: explicit `output_config.effort`, `output_config.format` (`json_schema`), `cache_control` on marked blocks, `"fallbacks": "default"` with fallback; no `thinking`, sampling or prefill; `count_tokens` without `max_tokens` and `fallbacks` | `src/wire_tests.rs`: every effort field by field, the forbidden fields, the count body |
| `wire::parse_message`, `parse_count`, `error_message` | text blocks joined (thinking skipped), the served model, every stop reason (refusal with `stop_details.category`), usage | `src/wire_tests.rs` |
| `ClaudeClient`, `ClaudeOptions` | one host (https, or http on loopback only), 3xx is an error and never followed, retries of 429/5xx and refused connections with backoff and `retry-after` (capped 60 s), no retry of 400/401/403/404/413, a timeout or a dropped connection after sending is `maybeCharged` and not retried, cancellation interrupts the backoff; tracing records status, attempt and usage only | `src/client_tests.rs` (`FakeHttpClient`, `FakeClock`), `tests/claude_int.rs` (loopback: the exchange on the wire, a hung server, a redirect to a second server that receives nothing) |
| `examples/smoke.rs` | the manual smoke test (charged; needs `GITAVERSE_SMOKE=1` and `ANTHROPIC_API_KEY`); never run by `cargo test` or by agents | none (not a test) |

Deviations from the plan: the smoke example uses `gitaverse-adapter-os`'s TLS client, taken as a dev-dependency only (no adapter-to-adapter normal edge). A connection error counts as "before sending" only with `ECONNREFUSED`; any other connection failure is reported as possibly charged.
