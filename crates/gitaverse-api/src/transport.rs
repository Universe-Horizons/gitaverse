//! Transports (Adapter): how frames travel between a client and a server. Port of the TS
//! `Transport` interface (`envelope.ts`), `transports/in-process.ts` and
//! `transports/message-port.ts` (rust-coding-standards.md §14.6).
//!
//! - [`InProcessTransport`]: two connected endpoints in one process; frames stay typed and
//!   payloads are shared, never serialised (the `create_core` client, the CLI, tests).
//! - [`ChannelTransport`]: frames as JSON text over a pair of `async_channel`s; it replaces the
//!   TS `MessagePortTransport` and can be bridged to a pipe, socket or stdio.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use async_channel::{Receiver, Sender};
use gitaverse_kernel::{AppError, BoxFuture, Release, Result};

use crate::envelope::Envelope;
use crate::wire::{envelope_from_json, envelope_to_json};

/// A bidirectional frame channel (TS `Transport`: `send`, `onMessage`, `close`, `onClose`).
///
/// A transport has one reader (the server's connection task or the client's reader task), which
/// awaits [`recv`](Self::recv) in a loop.
pub trait Transport: Send + Sync + 'static {
    /// Queues a frame for the peer. Never blocks; after close the frame is dropped and `Ok`.
    ///
    /// # Errors
    ///
    /// Only when the frame cannot be sent: a text transport cannot encode it (TS
    /// `DataCloneError`), or a custom transport refuses it.
    fn send(&self, frame: Envelope) -> Result<()>;

    /// The next frame from the peer, in order; `None` once closed.
    fn recv(&self) -> BoxFuture<'_, Option<Envelope>>;

    /// Closes both ends (idempotent).
    fn close(&self);

    /// Whether the transport is closed (from either side).
    fn is_closed(&self) -> bool;

    /// Runs `f` once when the channel closes from either side, at once if it already has.
    /// Dropping the returned handle unregisters `f`.
    fn on_close(&self, f: Box<dyn FnOnce() + Send>) -> Release;
}

type CloseFn = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct CloseInner {
    closed: bool,
    next: u64,
    listeners: Vec<(u64, CloseFn)>,
}

/// The closed flag and close listeners of a transport (shared by both ends of a pair).
#[derive(Default)]
pub(crate) struct CloseState {
    inner: Mutex<CloseInner>,
}

impl CloseState {
    fn lock(&self) -> std::sync::MutexGuard<'_, CloseInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Marks the state closed and runs every listener once (outside the lock); `false` when it
    /// was already closed.
    pub(crate) fn shut(&self) -> bool {
        let listeners = {
            let mut inner = self.lock();
            if inner.closed {
                return false;
            }
            inner.closed = true;
            std::mem::take(&mut inner.listeners)
        };
        for (_, f) in listeners {
            f();
        }
        true
    }

    pub(crate) fn on_close(self: &Arc<Self>, f: CloseFn) -> Release {
        let mut inner = self.lock();
        if inner.closed {
            drop(inner);
            f();
            return Release::noop();
        }
        inner.next += 1;
        let id = inner.next;
        inner.listeners.push((id, f));
        drop(inner);
        let state = Arc::downgrade(self);
        Release::new(move || {
            if let Some(state) = state.upgrade() {
                let removed = {
                    let mut inner = state.lock();
                    inner
                        .listeners
                        .iter()
                        .position(|(i, _)| *i == id)
                        .map(|at| inner.listeners.remove(at))
                };
                drop(removed);
            }
        })
    }
}

// --- in process -------------------------------------------------------------------------------

/// Options of [`InProcessTransport::pair_with`] (TS `InProcessOptions`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InProcessOptions {
    /// Round-trip every frame through the JSON codec, as a text transport would (the
    /// counterpart of TS `clone: true`, the structured clone of a `MessagePort`; default
    /// false: frames are passed by reference).
    pub json: bool,
}

/// One end of an in-process pair (TS `InProcessTransport`): frames are delivered
/// asynchronously (nothing reaches the peer until its reader polls, so a sender is never
/// re-entered) and in order; payloads are shared, not copied.
pub struct InProcessTransport {
    tx: Sender<Envelope>,
    rx: Receiver<Envelope>,
    state: Arc<CloseState>,
    json: bool,
}

impl fmt::Debug for InProcessTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InProcessTransport")
            .field("closed", &self.state.is_closed())
            .field("json", &self.json)
            .finish_non_exhaustive()
    }
}

impl InProcessTransport {
    /// A connected `(client, server)` pair passing frames by reference.
    pub fn pair() -> (Arc<Self>, Arc<Self>) {
        Self::pair_with(InProcessOptions::default())
    }

    /// A connected `(client, server)` pair with `opts`.
    pub fn pair_with(opts: InProcessOptions) -> (Arc<Self>, Arc<Self>) {
        let (a_tx, b_rx) = async_channel::unbounded();
        let (b_tx, a_rx) = async_channel::unbounded();
        let state = Arc::new(CloseState::default());
        let a = Self {
            tx: a_tx,
            rx: a_rx,
            state: Arc::clone(&state),
            json: opts.json,
        };
        let b = Self {
            tx: b_tx,
            rx: b_rx,
            state,
            json: opts.json,
        };
        (Arc::new(a), Arc::new(b))
    }
}

impl Transport for InProcessTransport {
    fn send(&self, frame: Envelope) -> Result<()> {
        if self.state.is_closed() {
            return Ok(());
        }
        let frame = if self.json {
            envelope_from_json(&envelope_to_json(&frame)?).map_err(|e| {
                AppError::internal(format!(
                    "a frame did not survive the JSON codec: {}",
                    e.message().fallback
                ))
            })?
        } else {
            frame
        };
        // Unbounded: fails only when the channel closed, and then the frame is dropped.
        drop(self.tx.try_send(frame));
        Ok(())
    }

    fn recv(&self) -> BoxFuture<'_, Option<Envelope>> {
        Box::pin(async move {
            if self.state.is_closed() {
                return None;
            }
            match self.rx.recv().await {
                // Frames still queued when the pair closed are dropped (TS drops in-flight
                // frames of a closed endpoint).
                Ok(frame) if !self.state.is_closed() => Some(frame),
                _ => None,
            }
        })
    }

    fn close(&self) {
        self.state.shut();
        self.tx.close();
        self.rx.close();
    }

    fn is_closed(&self) -> bool {
        self.state.is_closed()
    }

    fn on_close(&self, f: Box<dyn FnOnce() + Send>) -> Release {
        self.state.on_close(f)
    }
}

// --- channel (JSON text) ----------------------------------------------------------------------

/// Called with the text of a frame that is not a well-formed envelope (it is dropped).
pub type InvalidFrameFn = Arc<dyn Fn(&str) + Send + Sync>;

/// Options of a [`ChannelTransport`] (TS `MessagePortTransportOptions`).
#[derive(Clone, Default)]
pub struct ChannelOptions {
    /// Called with texts that are not well-formed envelopes (TS `onInvalid`).
    pub on_invalid: Option<InvalidFrameFn>,
}

impl fmt::Debug for ChannelOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelOptions")
            .field("on_invalid", &self.on_invalid.is_some())
            .finish()
    }
}

/// A transport whose frames travel as JSON text (the wire codec, [`crate::wire`]) over two
/// unbounded `async_channel`s: the port of `MessagePortTransport`. Typed payloads are encoded
/// on [`send`](Transport::send) and frames decoded on [`recv`](Transport::recv); a text that is
/// not an envelope is dropped and reported to [`ChannelOptions::on_invalid`].
///
/// [`pair`](Self::pair) connects two ends in one process; [`new`](Self::new) wraps existing
/// channel ends, so a host can bridge the same frames to a pipe, socket or stdio. Closing
/// either end closes both channels; the peer notices on its next `recv` (or `is_closed`).
pub struct ChannelTransport {
    tx: Sender<String>,
    rx: Receiver<String>,
    state: Arc<CloseState>,
    on_invalid: Option<InvalidFrameFn>,
}

impl fmt::Debug for ChannelTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelTransport")
            .field("closed", &self.state.is_closed())
            .finish_non_exhaustive()
    }
}

impl ChannelTransport {
    /// A transport over `tx` (frames to the peer) and `rx` (frames from the peer).
    pub fn new(tx: Sender<String>, rx: Receiver<String>, opts: ChannelOptions) -> Self {
        Self {
            tx,
            rx,
            state: Arc::new(CloseState::default()),
            on_invalid: opts.on_invalid,
        }
    }

    /// A connected `(client, server)` pair in one process.
    pub fn pair() -> (Arc<Self>, Arc<Self>) {
        Self::pair_with(ChannelOptions::default(), ChannelOptions::default())
    }

    /// A connected pair with options per end.
    pub fn pair_with(client: ChannelOptions, server: ChannelOptions) -> (Arc<Self>, Arc<Self>) {
        let (a_tx, b_rx) = async_channel::unbounded();
        let (b_tx, a_rx) = async_channel::unbounded();
        let state = Arc::new(CloseState::default());
        let a = Self {
            tx: a_tx,
            rx: a_rx,
            state: Arc::clone(&state),
            on_invalid: client.on_invalid,
        };
        let b = Self {
            tx: b_tx,
            rx: b_rx,
            state,
            on_invalid: server.on_invalid,
        };
        (Arc::new(a), Arc::new(b))
    }

    /// Marks this end closed when either channel is (the peer closed them).
    fn observe(&self) -> bool {
        if !self.state.is_closed() && (self.rx.is_closed() || self.tx.is_closed()) {
            self.tx.close();
            self.rx.close();
            self.state.shut();
        }
        self.state.is_closed()
    }
}

impl Transport for ChannelTransport {
    fn send(&self, frame: Envelope) -> Result<()> {
        if self.observe() {
            return Ok(());
        }
        let text = envelope_to_json(&frame)?;
        drop(self.tx.try_send(text));
        Ok(())
    }

    fn recv(&self) -> BoxFuture<'_, Option<Envelope>> {
        Box::pin(async move {
            loop {
                if self.observe() {
                    return None;
                }
                let Ok(text) = self.rx.recv().await else {
                    self.observe();
                    return None;
                };
                if self.state.is_closed() {
                    return None;
                }
                match envelope_from_json(&text) {
                    Ok(frame) => return Some(frame),
                    Err(e) => {
                        tracing::debug!(
                            component = "ChannelTransport",
                            reason = %e.message().fallback,
                            "malformed frame dropped"
                        );
                        if let Some(report) = &self.on_invalid {
                            report(&text);
                        }
                    }
                }
            }
        })
    }

    fn close(&self) {
        self.tx.close();
        self.rx.close();
        self.state.shut();
    }

    fn is_closed(&self) -> bool {
        self.observe()
    }

    fn on_close(&self, f: Box<dyn FnOnce() + Send>) -> Release {
        self.observe();
        self.state.on_close(f)
    }
}
