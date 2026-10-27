//! `AvatarService` (F-008): author avatars. Initials always work offline; image providers
//! (Gravatar opt-in in Round 1, hosting providers later) are strategies tried in order. Port of
//! `queries/avatar-service.ts`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_domain::Identity;
use gitaverse_kernel::{
    BoxFuture, CallOptions, CancellationToken, Lru, Priority, Result, SingleFlight,
};
use gitaverse_ports::{ClockPort, DocumentStorePort, HttpClientPort, HttpMethod, HttpRequest};
use serde::{Deserialize, Serialize};

use crate::internal::call::lock;
use crate::internal::sha256::sha256_hex;

/// Number of avatar colours; `AvatarRef` colours are indices `0 .. AVATAR_PALETTE_SIZE`
/// (TS `avatarPaletteSize`).
pub const AVATAR_PALETTE_SIZE: u32 = 16;

/// How to draw an author: initials on a colour, or an image (with the initials as the
/// placeholder while it loads and the fallback when it fails).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AvatarRef {
    /// Initials on a colour.
    Initials {
        /// Up to two initials.
        initials: String,
        /// Colour index.
        color: u32,
    },
    /// An image.
    Image {
        /// The image URL.
        url: String,
        /// The [`AvatarProvider::id`] that supplied the image.
        provider: String,
        /// Up to two initials.
        initials: String,
        /// Colour index.
        color: u32,
    },
}

/// What a provider may use. `http` is `None` when the host gave the service no HTTP client.
#[derive(Clone)]
pub struct AvatarProviderContext {
    /// The HTTP client, when the host gave one.
    pub http: Option<Arc<dyn HttpClientPort>>,
    /// The document store (remembered answers).
    pub store: Arc<dyn DocumentStorePort>,
}

impl std::fmt::Debug for AvatarProviderContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AvatarProviderContext")
            .field("http", &self.http.is_some())
            .finish_non_exhaustive()
    }
}

/// An avatar image source (Strategy). Providers must not contact the network unless the user
/// opted in to them.
pub trait AvatarProvider: Send + Sync {
    /// Identifies the provider in [`AvatarRef::Image`].
    fn id(&self) -> &str;

    /// The image URL for `identity`, or `None` when this provider has none.
    ///
    /// # Errors
    ///
    /// Transient failures (the service falls back to the next provider); `Cancelled` from
    /// `opts`.
    fn resolve<'a>(
        &'a self,
        identity: &'a Identity,
        ctx: &'a AvatarProviderContext,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>>;
}

/// Remembered resolutions (per email and name) of one service.
const RESOLVED_MAX: usize = 2048;

struct AvatarInner {
    providers: Vec<Arc<dyn AvatarProvider>>,
    ctx: AvatarProviderContext,
    resolved: Mutex<Option<Lru<String, AvatarRef>>>,
}

/// Resolves avatars: each provider in order, then initials. Results are kept in memory (bounded
/// LRU) and concurrent requests for the same identity share one resolution.
pub struct AvatarService {
    inner: Arc<AvatarInner>,
    flight: SingleFlight<String, AvatarRef>,
}

impl std::fmt::Debug for AvatarService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AvatarService")
            .field("providers", &self.inner.providers.len())
            .finish_non_exhaustive()
    }
}

impl AvatarService {
    /// A service trying `providers` in order, remembering answers in `store`, with `http` when
    /// the host has a client (the TS `logger` is `tracing`).
    pub fn new(
        providers: Vec<Arc<dyn AvatarProvider>>,
        store: Arc<dyn DocumentStorePort>,
        http: Option<Arc<dyn HttpClientPort>>,
    ) -> Self {
        Self {
            inner: Arc::new(AvatarInner {
                providers,
                ctx: AvatarProviderContext { http, store },
                resolved: Mutex::new(Lru::new(RESOLVED_MAX).ok()),
            }),
            flight: SingleFlight::new(),
        }
    }

    /// The avatar of `identity`. Never fails because of a provider: a provider error falls back
    /// to the next provider and finally to initials. Providers run with `o`'s `priority`
    /// (default `Background`) and `timeout`; concurrent calls for one identity share the first
    /// caller's.
    ///
    /// # Errors
    ///
    /// Only `Cancelled`/`Timeout` from `o`.
    pub async fn resolve(&self, identity: &Identity, o: &CallOptions) -> Result<AvatarRef> {
        o.cancel.check()?;
        let key = identity_key(identity);
        let hit = lock(&self.inner.resolved)
            .as_mut()
            .and_then(|lru| lru.get(&key).cloned());
        if let Some(hit) = hit {
            return Ok(hit);
        }
        let inner = Arc::clone(&self.inner);
        let identity = identity.clone();
        let options = CallOptions {
            cancel: CancellationToken::new(),
            priority: Some(o.priority.unwrap_or(Priority::Background)),
            timeout: o.timeout,
            correlation_id: o.correlation_id.clone(),
        };
        let subscription = CallOptions::with_cancel(o.cancel.clone());
        self.flight
            .run(key, &subscription, move |token| async move {
                let opts = CallOptions {
                    cancel: token,
                    ..options
                };
                inner.resolve(&identity, &opts).await
            })
            .await
    }

    /// Forgets remembered resolutions (e.g. after the user toggled Gravatar).
    pub fn clear(&self) {
        if let Some(lru) = lock(&self.inner.resolved).as_mut() {
            lru.clear();
        }
    }
}

impl AvatarInner {
    async fn resolve(&self, identity: &Identity, o: &CallOptions) -> Result<AvatarRef> {
        let initials = initials_of(identity);
        let color = avatar_color(identity);
        for provider in &self.providers {
            let r = provider.resolve(identity, &self.ctx, o).await;
            o.cancel.check()?;
            match r {
                Err(e) => {
                    tracing::debug!(
                        component = "AvatarService",
                        provider = provider.id(),
                        code = e.code().as_str(),
                        "avatar provider failed"
                    );
                }
                Ok(Some(url)) => {
                    let image = AvatarRef::Image {
                        url,
                        provider: provider.id().to_owned(),
                        initials,
                        color,
                    };
                    self.remember(identity, &image);
                    return Ok(image);
                }
                Ok(None) => {}
            }
        }
        let fallback = AvatarRef::Initials { initials, color };
        self.remember(identity, &fallback);
        Ok(fallback)
    }

    fn remember(&self, identity: &Identity, value: &AvatarRef) {
        if let Some(lru) = lock(&self.resolved).as_mut() {
            lru.set(identity_key(identity), value.clone());
        }
    }
}

fn normalized_email(identity: &Identity) -> String {
    identity.email.trim().to_lowercase()
}

fn identity_key(identity: &Identity) -> String {
    format!("{}\0{}", normalized_email(identity), identity.name.trim())
}

fn first_letter(word: &str) -> Option<char> {
    word.chars().find(|c| c.is_alphabetic() || c.is_numeric())
}

/// Up to two initials: the first letters of the first and last words of the name (`Ada
/// Lovelace` → `AL`, `josé` → `J`), else the first letter of the email's local part, else `?`.
/// Unicode-aware (letters outside ASCII and astral characters are kept whole). TS `initialsOf`.
pub fn initials_of(identity: &Identity) -> String {
    let words: Vec<char> = identity
        .name
        .split_whitespace()
        .filter_map(first_letter)
        .collect();
    if let Some(first) = words.first() {
        let mut out: String = first.to_uppercase().collect();
        if words.len() > 1
            && let Some(last) = words.last()
        {
            out.extend(last.to_uppercase());
        }
        return out;
    }
    let email = identity.email.trim();
    let local = email.split('@').next().unwrap_or("");
    first_letter(local).map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

/// A stable colour index for the identity: FNV-1a over the UTF-16 code units of the normalised
/// email, else of the trimmed name (TS `avatarColor`).
pub fn avatar_color(identity: &Identity) -> u32 {
    let email = normalized_email(identity);
    let basis = if email.is_empty() {
        identity.name.trim().to_owned()
    } else {
        email
    };
    let mut hash: u32 = 0x811c_9dc5;
    for unit in basis.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash % AVATAR_PALETTE_SIZE
}

/// Options of [`GravatarProvider`].
#[derive(Clone)]
pub struct GravatarOptions {
    /// The user's opt-in, read on every resolution (Gravatar is off by default, privacy).
    pub enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Image size in pixels (default 64, clamped to `1..=2048`).
    pub size: Option<u32>,
    /// Enables expiry of remembered answers (`ttl`); without a clock they never expire. The
    /// wall clock: answers are remembered across processes.
    pub clock: Option<Arc<dyn ClockPort>>,
    /// How long a remembered answer is trusted (default 7 days).
    pub ttl: Option<Duration>,
}

impl std::fmt::Debug for GravatarOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GravatarOptions")
            .field("size", &self.size)
            .field("ttl", &self.ttl)
            .finish_non_exhaustive()
    }
}

/// The remembered answer (document `avatars/gravatar/<hash>`, TS zod schema
/// `{ v: 1, exists: boolean, at: number }`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct GravatarCache {
    v: u32,
    exists: bool,
    at: u64,
}

const GRAVATAR_CACHE_VERSION: u32 = 1;
const DEFAULT_TTL: Duration = Duration::from_hours(7 * 24);

/// Gravatar (opt-in): the image at `https://gravatar.com/avatar/<sha256(email)>`. Existence is
/// checked once with a `HEAD` request (`d=404`) and remembered in the document store
/// (`avatars/gravatar/<hash>`), so known authors cost no request. Nothing is requested while
/// `enabled()` is false or no HTTP client is available.
pub struct GravatarProvider {
    enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    size: u32,
    clock: Option<Arc<dyn ClockPort>>,
    ttl: Duration,
}

impl std::fmt::Debug for GravatarProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GravatarProvider")
            .field("size", &self.size)
            .field("ttl", &self.ttl)
            .finish_non_exhaustive()
    }
}

impl GravatarProvider {
    /// A provider with `opts`.
    pub fn new(opts: GravatarOptions) -> Self {
        Self {
            enabled: opts.enabled,
            size: opts.size.unwrap_or(64).clamp(1, 2048),
            clock: opts.clock,
            ttl: opts.ttl.unwrap_or(DEFAULT_TTL),
        }
    }

    /// The image URL Gravatar serves for `email` (no request is made).
    pub fn url_for(&self, email: &str) -> String {
        let hash = sha256_hex(&email.trim().to_lowercase());
        format!("https://gravatar.com/avatar/{hash}?s={}&d=404", self.size)
    }

    fn now_ms(&self) -> u64 {
        self.clock.as_ref().map_or(0, |c| {
            u64::try_from(c.now().as_millis()).unwrap_or(u64::MAX)
        })
    }

    fn fresh(&self, at: u64) -> bool {
        if self.clock.is_none() {
            return true;
        }
        let ttl = u64::try_from(self.ttl.as_millis()).unwrap_or(u64::MAX);
        self.now_ms().saturating_sub(at) < ttl
    }

    async fn lookup(
        &self,
        identity: &Identity,
        ctx: &AvatarProviderContext,
        o: &CallOptions,
    ) -> Result<Option<String>> {
        let email = identity.email.trim().to_lowercase();
        let Some(http) = ctx.http.as_ref() else {
            return Ok(None);
        };
        if !(self.enabled)() || email.is_empty() || !email.contains('@') {
            return Ok(None);
        }
        let hash = sha256_hex(&email);
        let url = self.url_for(&email);
        let name = format!("avatars/gravatar/{hash}");
        let mut version = None;
        if let Ok(Some(stored)) = ctx.store.read(&name, o).await {
            version = Some(stored.version);
            if let Ok(cached) = serde_json::from_value::<GravatarCache>(stored.doc)
                && cached.v == GRAVATAR_CACHE_VERSION
                && self.fresh(cached.at)
            {
                return Ok(cached.exists.then_some(url));
            }
        }
        let mut request = HttpRequest::new(HttpMethod::Head, url.clone());
        request.follow_redirects = true;
        request.max_response_bytes = Some(0);
        let response = http.request(&request, o).await?;
        let exists = match response.status {
            200 => true,
            404 => false,
            _ => return Ok(None),
        };
        let doc = GravatarCache {
            v: GRAVATAR_CACHE_VERSION,
            exists,
            at: self.now_ms(),
        };
        if let Ok(value) = serde_json::to_value(doc) {
            // Best effort: a concurrent writer (Stale) or a store failure only costs a later
            // request.
            let _ = ctx.store.write(&name, &value, version, o).await;
        }
        Ok(exists.then_some(url))
    }
}

impl AvatarProvider for GravatarProvider {
    fn id(&self) -> &'static str {
        "gravatar"
    }

    fn resolve<'a>(
        &'a self,
        identity: &'a Identity,
        ctx: &'a AvatarProviderContext,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(self.lookup(identity, ctx, opts))
    }
}

#[cfg(test)]
#[path = "avatar_service_tests.rs"]
mod tests;
