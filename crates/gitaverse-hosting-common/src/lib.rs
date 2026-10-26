//! Gitaverse hosting common (layer L4): the helpers the six hosting adapters share.
//!
//! The TypeScript hosting packages (`packages/adapter-hosting-{github,gitlab,bitbucket-cloud,
//! bitbucket-dc,azure,gitea}`) share no code: each one copies its HTTP layer, error mapping and
//! JSON readers, and leans on JavaScript built-ins (`Date.parse`, `Number`,
//! `encodeURIComponent`, `URLSearchParams`, `TextDecoder`, `btoa`) that Rust does not have. This
//! crate ports those shared mechanics once, so the six Rust adapters behave alike and the
//! JavaScript semantics live in one tested place:
//!
//! - [`js`]: `Date.parse` ([`js::date_parse`]), `Number(string)` ([`js::number`]),
//!   `encodeURIComponent`, UTF-16 lengths and prefixes, and `TextDecoder` decoding.
//! - [`json`]: total readers over `serde_json::Value` (TS `json.ts` and `util.ts` of the
//!   adapters: `str`, `num`, `bool`, `obj`, `objects`) and [`json::parse_json`].
//! - [`web`]: `URLSearchParams` serialisation, WHATWG origins, base64 and the `Authorization`
//!   header values (Basic, Bearer) as [`Secret`](gitaverse_kernel::Secret)s.
//! - [`retry`]: exponential backoff and a cancellable sleep on the injected clock.
//! - `test_support` (feature `test-support`): a loopback HTTP/1.1 server and a plain-HTTP
//!   `HttpClientPort` for the adapters' integration tests (TS `__fixtures__/undici-http*.ts`
//!   and the `node:http` servers of the `*.int.test.ts` files).
//!
//! What stays in each adapter: the request loop, the retry and rate-limit policy, the error
//! mapping and the message keys. They differ between providers in the TypeScript sources (for
//! example which statuses are retried and how `Retry-After` is read), so sharing them would
//! change behaviour.
//!
//! Source files ported here: `adapter-hosting-azure/src/json.ts` (readers),
//! `adapter-hosting-bitbucket-cloud/src/json.ts` (readers, `parseJson`) and `api.ts`
//! (`base64Utf8`, `authorization`), `adapter-hosting-azure/src/transport.ts` (`authorization`),
//! `adapter-hosting-bitbucket-dc/src/util.ts` (readers, `truncate`, `sleep`), the `sleep` and
//! `#backoff` methods of the GitHub, Gitea and GitLab clients, and the undici test clients.

pub mod js;
pub mod json;
pub mod retry;
pub mod web;

#[cfg(feature = "test-support")]
pub mod test_support;
