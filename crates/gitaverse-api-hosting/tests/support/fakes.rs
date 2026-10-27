//! Port of `src/__fixtures__/fakes.ts`: a scripted loopback listener, a deterministic random
//! source and an in-memory credential store. Obviously fake data only. (The same fakes as the
//! integration-core tests' `fakes.ts`, which this package's TS fixtures duplicate.)

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_lite::FutureExt as _;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, Deferred, ErrorCode, Message, Resolver, Result, deferred,
};
use gitaverse_ports::{
    CredentialStorePort, GitCredential, LoopbackCallback, LoopbackListener, LoopbackListenerPort,
    LoopbackPage, SecureRandomPort,
};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Deterministic "random" bytes (a counter); never use outside tests.
#[derive(Default)]
pub struct SequenceRandom {
    n: Mutex<u64>,
    pub requests: Mutex<Vec<usize>>,
}

impl SecureRandomPort for SequenceRandom {
    fn bytes(&self, length: usize) -> Result<Vec<u8>> {
        lock(&self.requests).push(length);
        let mut n = lock(&self.n);
        let mut out = Vec::with_capacity(length);
        for _ in 0..length {
            out.push(u8::try_from((*n * 37 + 11) & 0xff).unwrap());
            *n += 1;
        }
        Ok(out)
    }
}

/// One delivered request: its query and the page the browser receives.
type Delivery = (BTreeMap<String, String>, Resolver<LoopbackPage>);

/// The shared state of one scripted listener.
pub struct ListenerState {
    pub redirect_uri: String,
    released: AtomicBool,
    queue: Mutex<VecDeque<Delivery>>,
    waiter: Mutex<Option<Resolver<()>>>,
}

impl ListenerState {
    /// Whether the listener was closed (TS `released`).
    pub fn released(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }

    /// Simulates the browser hitting the redirect URI; resolves with the page shown.
    pub fn deliver(&self, query: &[(&str, &str)]) -> Deferred<LoopbackPage> {
        let (resolver, page) = deferred();
        let query = query
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        lock(&self.queue).push_back((query, resolver));
        if let Some(w) = lock(&self.waiter).take() {
            w.resolve(());
        }
        page
    }

    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        if let Some(w) = lock(&self.waiter).take() {
            w.resolve(());
        }
    }
}

/// A loopback listener port whose requests the test delivers with `deliver(query)`.
#[derive(Default)]
pub struct FakeLoopback {
    pub listeners: Mutex<Vec<Arc<ListenerState>>>,
    pub fail_listen: Mutex<Option<AppError>>,
    port: AtomicUsize,
}

impl FakeLoopback {
    pub fn new() -> Self {
        Self {
            port: AtomicUsize::new(49152),
            ..Self::default()
        }
    }

    /// The most recent listener.
    pub fn last(&self) -> Arc<ListenerState> {
        lock(&self.listeners)
            .last()
            .cloned()
            .expect("no listener yet")
    }
}

impl LoopbackListenerPort for FakeLoopback {
    fn listen<'a>(
        &'a self,
        path: &'a str,
        o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Box<dyn LoopbackListener>>> {
        Box::pin(async move {
            o.cancel.check()?;
            if let Some(e) = lock(&self.fail_listen).clone() {
                return Err(e);
            }
            let port = self.port.fetch_add(1, Ordering::SeqCst);
            let state = Arc::new(ListenerState {
                redirect_uri: format!("http://127.0.0.1:{port}{path}"),
                released: AtomicBool::new(false),
                queue: Mutex::new(VecDeque::new()),
                waiter: Mutex::new(None),
            });
            lock(&self.listeners).push(Arc::clone(&state));
            Ok(Box::new(FakeListener { state }) as Box<dyn LoopbackListener>)
        })
    }
}

struct FakeListener {
    state: Arc<ListenerState>,
}

impl Drop for FakeListener {
    fn drop(&mut self) {
        self.state.release();
    }
}

struct FakeCallback {
    query: BTreeMap<String, String>,
    page: Mutex<Option<Resolver<LoopbackPage>>>,
}

impl LoopbackCallback for FakeCallback {
    fn query(&self) -> &BTreeMap<String, String> {
        &self.query
    }

    fn respond(&self, page: LoopbackPage) {
        if let Some(r) = lock(&self.page).take() {
            r.resolve(page);
        }
    }
}

impl LoopbackListener for FakeListener {
    fn redirect_uri(&self) -> &str {
        &self.state.redirect_uri
    }

    fn next<'a>(&'a self, o: &'a CallOptions) -> BoxFuture<'a, Result<Box<dyn LoopbackCallback>>> {
        Box::pin(async move {
            loop {
                if self.state.released() {
                    return Err(AppError::new(ErrorCode::Io, Message::new("x", "closed")));
                }
                if let Some((query, page)) = lock(&self.state.queue).pop_front() {
                    return Ok(Box::new(FakeCallback {
                        query,
                        page: Mutex::new(Some(page)),
                    }) as Box<dyn LoopbackCallback>);
                }
                o.cancel.check()?;
                let (resolver, woken) = deferred::<()>();
                *lock(&self.state.waiter) = Some(resolver);
                let cancel = o.cancel.clone();
                async {
                    woken.await;
                }
                .or(async move {
                    cancel.cancelled().await;
                })
                .await;
                o.cancel.check()?;
            }
        })
    }
}

/// A credential store keeping credentials per host and username (like M-26's session store).
#[derive(Default)]
pub struct MemoryCredentialStore {
    pub creds: Mutex<BTreeMap<String, GitCredential>>,
    pub ops: Mutex<Vec<String>>,
    pub fail_approve: Mutex<Option<AppError>>,
    pub fail_reject: Mutex<Option<AppError>>,
    pub fail_fill: Mutex<Option<AppError>>,
}

impl MemoryCredentialStore {
    pub fn get(&self, host: &str, user: &str) -> Option<GitCredential> {
        lock(&self.creds).get(&format!("{host}\n{user}")).cloned()
    }

    pub fn len(&self) -> usize {
        lock(&self.creds).len()
    }

    pub fn ops(&self) -> Vec<String> {
        lock(&self.ops).clone()
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl CredentialStorePort for MemoryCredentialStore {
    fn fill<'a>(
        &'a self,
        url: &'a str,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitCredential>>> {
        Box::pin(async move {
            lock(&self.ops).push(format!("fill {url}"));
            if let Some(e) = lock(&self.fail_fill).clone() {
                return Err(e);
            }
            // `^https://(?:([^@/]+)@)?([^/]+)/`
            let Some(rest) = url.strip_prefix("https://") else {
                return Ok(None);
            };
            let Some(slash) = rest.find('/') else {
                return Ok(None);
            };
            let authority = &rest[..slash];
            let (user, host) = match authority.split_once('@') {
                Some((u, h)) => (Some(percent_decode(u)), h),
                None => (None, authority),
            };
            let creds = lock(&self.creds);
            Ok(creds
                .values()
                .find(|c| {
                    c.host == host && user.as_ref().is_none_or(|u| c.username.as_ref() == Some(u))
                })
                .cloned())
        })
    }

    fn approve<'a>(
        &'a self,
        cred: &'a GitCredential,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let user = cred.username.clone().unwrap_or_default();
            lock(&self.ops).push(format!("approve {} {user}", cred.host));
            if let Some(e) = lock(&self.fail_approve).clone() {
                return Err(e);
            }
            lock(&self.creds).insert(format!("{}\n{user}", cred.host), cred.clone());
            Ok(())
        })
    }

    fn reject<'a>(
        &'a self,
        cred: &'a GitCredential,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let user = cred.username.clone().unwrap_or_default();
            lock(&self.ops).push(format!("reject {} {user}", cred.host));
            if let Some(e) = lock(&self.fail_reject).clone() {
                return Err(e);
            }
            lock(&self.creds).remove(&format!("{}\n{user}", cred.host));
            Ok(())
        })
    }

    fn forget_all<'a>(&'a self, _o: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            lock(&self.creds).clear();
            Ok(())
        })
    }
}
