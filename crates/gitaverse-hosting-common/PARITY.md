# gitaverse-hosting-common parity

Helpers the six hosting adapters share (rust-port-plan.md §2 and §6, wave 3; ADR-0005). The TypeScript hosting packages share no code: each copies its HTTP plumbing and relies on JavaScript built-ins. This crate has no TypeScript package of its own, so it has no TS test file rows. It ports, once, the pieces the packages copy or get from the JavaScript runtime:

| Rust item                                                             | TS source it replaces                                                                                                           |
| --------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `js::date_parse`                                                      | `Date.parse` (V8) in the mappers and `retryAfterMs` of GitHub, Gitea, GitLab, Bitbucket Cloud and Bitbucket Data Center         |
| `js::number`                                                          | `Number(string)` in GitHub's and Gitea's `retryAfterMs`                                                                         |
| `js::encode_uri_component`, `web::search_params`                      | `encodeURIComponent`, `URLSearchParams` (all six)                                                                               |
| `js::decode_uri_component`                                            | `decodeURIComponent` (Azure remote paths, Bitbucket Data Center `X-AUSERNAME`)                                                  |
| `js::trim`                                                            | `String.prototype.trim` (GitHub, Bitbucket Cloud, Bitbucket Data Center, Azure)                                                 |
| `js::utf16_len`, `js::utf16_prefix`                                   | `text.length`, `slice` and the surrogate guard of `bitbucket-dc/src/util.ts` `truncate` (also the `clip` helpers)               |
| `js::decode_utf8`, `json::parse_json`                                 | `TextDecoder` + `JSON.parse` (`parseJson` of Azure and Bitbucket Cloud, `textOf` of GitHub and Gitea)                           |
| `json::JsonExt`                                                       | `asObject`/`str`/`num`/`bool`/`obj`/`objects` of `azure/src/json.ts`, `bitbucket-cloud/src/json.ts`, `bitbucket-dc/src/util.ts` |
| `web::origin`, `web::same_origin`                                     | `new URL(x).origin` comparisons before following a redirect                                                                     |
| `web::base64`, `web::basic_authorization`, `web::token_authorization` | `btoa`/`base64Utf8` and `authorization` of Azure and Bitbucket Cloud; the `Bearer`/`token` headers of the others                |
| `retry::backoff`, `retry::sleep`                                      | `#backoff` and `#sleep` of the clients, `sleep` of `bitbucket-dc/src/util.ts`                                                   |
| `test_support::TestHttpClient` (feature `test-support`)               | `__fixtures__/undici-http*.ts` (all six)                                                                                        |
| `test_support::LoopbackServer` (feature `test-support`)               | the `node:http` servers of the `*.int.test.ts` files                                                                            |

The TS test cases of those helpers stay in the adapters' `PARITY.md` (for example `azure/src/json.test.ts`, `bitbucket-cloud/src/json.test.ts`): the adapter porters port them against these functions.

Rust tests (Rust-only, no TS counterpart): 39 (`cargo test -p gitaverse-hosting-common -- --list --include-ignored`): 31 unit and property tests in `src/` (V8 reference tables for `Date.parse`, `Number` and `decodeURIComponent` recorded with Node 22, `encodeURIComponent` and its round trip through `decodeURIComponent`, `trim`, `URLSearchParams`, `btoa`, origins, JSON readers, backoff and sleep on `FakeClock`, the server's request parser and response writer) and 8 loopback tests in `tests/test_support_int.rs` (`#[ignore = "real-git"]`: they open sockets on 127.0.0.1).

## Deviations from JavaScript

1. **Zone-less date-times are UTC.** `Date.parse("2024-03-05T10:20:30")` and asctime dates use the process time zone in JavaScript; `js::date_parse` reads them as UTC so results do not depend on the machine. Every API the adapters call sends a zone.
2. **Legacy numeric dates.** V8's legacy parser also reads `-5`, `120` or `10/21/2015` as dates; `js::date_parse` returns `None` for legacy strings without a month name that are not `YYYY-M-D`. The adapters read numbers with `Number` first or check for letters before calling `Date.parse`, so they never pass such values.
3. **Lone surrogates.** `json::parse_json` refuses a JSON string with an unpaired `\ud800`-style escape (`JSON.parse` accepts it), and `js::utf16_prefix` stops before a surrogate pair that `slice` would cut in half: Rust strings cannot hold lone surrogates.
4. **Integers above 2^53** keep their exact value in `serde_json::Value`; `JsonExt::num` returns the `f64` JavaScript sees, `JsonExt::uint` the exact integer.
