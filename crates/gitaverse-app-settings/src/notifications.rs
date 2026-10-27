//! `NotificationService`: the policy in front of toasts and desktop notifications (F-146):
//! severity filter, muted sources, de-duplication of repeats and routing per severity. It only
//! decides; hosts render what `notification.delivered` announces. There are no marketing or
//! promotional notifications by design. Port of `settings/notification-service.ts`.

use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{DetailValue, EventBus, Message, MessageParam, redact, redact_value};
use gitaverse_ports::ClockPort;
use serde::{Deserialize, Serialize};

use crate::doc_slot::lock;
use crate::errors::{millis, panic_text};
use crate::model::{NotificationPosition, NotificationRoute, NotificationSeverity, setting};
use crate::settings_service::{SettingsReadOptions, SettingsService};

/// A notification request (TS `Notification`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    /// How severe.
    pub severity: NotificationSeverity,
    /// Who raised it (`remote.push`, `hosting`), used for muting and routing diagnostics.
    pub source: String,
    /// Optional title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<Message>,
    /// The text.
    pub message: Message,
    /// Notifications with the same key are duplicates; defaults to severity, source and
    /// message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<String>,
    /// Opaque, serialisable data for the host (for instance a repository path).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<BTreeMap<String, DetailValue>>,
}

impl Notification {
    /// A notification of `severity` from `source` without title, key or data.
    pub fn new(
        severity: NotificationSeverity,
        source: impl Into<String>,
        message: Message,
    ) -> Self {
        Self {
            severity,
            source: source.into(),
            title: None,
            message,
            dedupe_key: None,
            data: None,
        }
    }
}

/// The route of a delivered notification (TS `Exclude<NotificationRoute, 'none'>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryRoute {
    /// `toast`.
    Toast,
    /// `desktop`.
    Desktop,
    /// `both`.
    Both,
}

/// A notification the host should show (TS `DeliveredNotification`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveredNotification {
    /// Sequence number, from 1.
    pub id: u64,
    /// The (redacted) notification.
    pub notification: Notification,
    /// Where to show it.
    pub route: DeliveryRoute,
    /// Where toasts appear.
    pub position: NotificationPosition,
    /// When it was delivered, milliseconds since the Unix epoch.
    pub at: u64,
    /// How many equal notifications were suppressed just before this one.
    pub suppressed_repeats: u64,
}

/// Why a notification was not delivered (TS `SuppressionReason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SuppressionReason {
    /// `disabled`.
    Disabled,
    /// `below-minimum`.
    BelowMinimum,
    /// `muted-source`.
    MutedSource,
    /// `duplicate`.
    Duplicate,
    /// `route-none`.
    RouteNone,
}

/// Events of [`NotificationService`] (TS `NotificationEvents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationEvent {
    /// `notification.delivered`.
    Delivered(DeliveredNotification),
    /// `notification.suppressed`.
    Suppressed {
        /// Why.
        reason: SuppressionReason,
        /// The (redacted) notification.
        notification: Notification,
        /// Duplicates counted so far in the current window (for `duplicate`).
        repeats: u64,
    },
}

impl NotificationEvent {
    /// The TypeScript event name.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Delivered(_) => "notification.delivered",
            Self::Suppressed { .. } => "notification.suppressed",
        }
    }
}

/// Distinct de-duplication keys remembered at once.
pub const MAX_TRACKED_NOTIFICATIONS: usize = 500;

#[derive(Debug, Clone, Copy)]
struct Seen {
    first_at: u64,
    repeats: u64,
}

/// The de-duplication state in insertion order (a JavaScript `Map`).
#[derive(Default)]
struct SeenMap {
    entries: HashMap<String, (u64, Seen)>,
    order: BTreeMap<u64, String>,
    next: u64,
}

impl SeenMap {
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut Seen> {
        self.entries.get_mut(key).map(|(_, s)| s)
    }

    fn remove(&mut self, key: &str) -> Option<Seen> {
        let (seq, seen) = self.entries.remove(key)?;
        self.order.remove(&seq);
        Some(seen)
    }

    fn insert(&mut self, key: String, seen: Seen) {
        self.remove(&key);
        let seq = self.next;
        self.next += 1;
        self.order.insert(seq, key.clone());
        self.entries.insert(key, (seq, seen));
    }

    fn oldest(&self) -> Option<String> {
        self.order.values().next().cloned()
    }

    fn keys_in_order(&self) -> Vec<String> {
        self.order.values().cloned().collect()
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

struct State {
    seen: SeenMap,
    next_id: u64,
}

/// Applies the notification policy from the settings (TS `NotificationService`).
pub struct NotificationService {
    events: EventBus<NotificationEvent>,
    settings: Arc<SettingsService>,
    clock: Arc<dyn ClockPort>,
    state: Mutex<State>,
}

impl std::fmt::Debug for NotificationService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotificationService")
            .finish_non_exhaustive()
    }
}

fn redact_message(m: &Message) -> Message {
    let params = m
        .params
        .iter()
        .map(|(k, v)| {
            let v = match v {
                MessageParam::Text(s) => {
                    // Key-aware redaction, as TS `redact` did for the params object.
                    let keyed = redact_value(&DetailValue::Map(
                        [((*k).to_owned(), DetailValue::Text(s.clone()))]
                            .into_iter()
                            .collect(),
                    ));
                    let text = match keyed {
                        DetailValue::Map(map) => match map.into_values().next() {
                            Some(DetailValue::Text(t)) => t,
                            _ => redact(s).into_owned(),
                        },
                        _ => redact(s).into_owned(),
                    };
                    MessageParam::Text(text)
                }
                n @ MessageParam::Number(_) => n.clone(),
            };
            (*k, v)
        })
        .collect();
    Message {
        key: m.key,
        fallback: redact(&m.fallback).into_owned().into(),
        params,
    }
}

fn clean(n: &Notification) -> Notification {
    Notification {
        severity: n.severity,
        source: redact(&n.source).into_owned(),
        title: n.title.as_ref().map(redact_message),
        message: redact_message(&n.message),
        dedupe_key: n.dedupe_key.as_deref().map(|k| redact(k).into_owned()),
        data: n
            .data
            .as_ref()
            .map(|d| match redact_value(&DetailValue::Map(d.clone())) {
                DetailValue::Map(m) => m,
                _ => BTreeMap::new(),
            }),
    }
}

fn default_key(n: &Notification) -> String {
    let params = if n.message.params.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::to_value(&n.message)
            .ok()
            .and_then(|m| m.get("params").cloned())
            .unwrap_or(serde_json::Value::Null)
    };
    serde_json::json!([
        n.severity.as_str(),
        n.source,
        n.message.key,
        n.message.fallback,
        params
    ])
    .to_string()
}

impl NotificationService {
    /// A service applying the settings of `settings`, stamping with `clock`.
    pub fn new(settings: Arc<SettingsService>, clock: Arc<dyn ClockPort>) -> Self {
        Self {
            events: EventBus::new(),
            settings,
            clock,
            state: Mutex::new(State {
                seen: SeenMap::default(),
                next_id: 1,
            }),
        }
    }

    /// Delivered and suppressed notifications.
    pub fn events(&self) -> &EventBus<NotificationEvent> {
        &self.events
    }

    /// Applies the policy to `n`. Never blocks; secrets that slipped into the message, its
    /// parameters or the data are redacted before listeners see them.
    ///
    /// - disabled, below `notifications.minSeverity`, or from a muted source: suppressed;
    /// - an equal notification inside `notifications.dedupeWindowMs`: suppressed and counted;
    /// - route `none` for its severity: suppressed;
    /// - otherwise `notification.delivered` fires with the route and position.
    ///
    /// Never panics either: a listener that panics is a defect in the listener, so the panic is
    /// caught and logged (`notification listener threw`) and the policy state stays consistent.
    pub fn notify(&self, n: &Notification) {
        let n = clean(n);
        let event = self.decide(n);
        // No lock is held here: listeners may call back into the service.
        let emitted = catch_unwind(AssertUnwindSafe(|| self.events.emit(&event)));
        if let Err(payload) = emitted {
            tracing::error!(
                module = "notifications",
                event = event.name(),
                error = %redact(&panic_text(payload.as_ref())),
                "notification listener threw"
            );
        }
    }

    /// Forgets de-duplication state (e.g. when the user dismisses all notifications).
    pub fn reset(&self) {
        lock(&self.state).seen.clear();
    }

    fn decide(&self, n: Notification) -> NotificationEvent {
        let s = &self.settings;
        let app = SettingsReadOptions::default();
        let suppress = |reason, notification, repeats| NotificationEvent::Suppressed {
            reason,
            notification,
            repeats,
        };
        if !s.get(setting::NOTIFICATIONS_ENABLED, &app) {
            return suppress(SuppressionReason::Disabled, n, 0);
        }
        if n.severity < s.get(setting::NOTIFICATIONS_MIN_SEVERITY, &app) {
            return suppress(SuppressionReason::BelowMinimum, n, 0);
        }
        if s.get(setting::NOTIFICATIONS_MUTED_SOURCES, &app)
            .contains(&n.source)
        {
            return suppress(SuppressionReason::MutedSource, n, 0);
        }
        let now = millis(self.clock.now());
        let window = s.get(setting::NOTIFICATIONS_DEDUPE_WINDOW_MS, &app);
        let routes = s.get(setting::NOTIFICATIONS_ROUTES, &app);
        let position = s.get(setting::UI_NOTIFICATION_POSITION, &app);
        let mut state = lock(&self.state);
        let mut suppressed_repeats = 0;
        if window > 0 {
            let key = n.dedupe_key.clone().unwrap_or_else(|| default_key(&n));
            prune(&mut state.seen, now, window);
            if let Some(prior) = state.seen.get_mut(&key) {
                if now.saturating_sub(prior.first_at) < window {
                    prior.repeats += 1;
                    let repeats = prior.repeats;
                    return suppress(SuppressionReason::Duplicate, n, repeats);
                }
                suppressed_repeats = prior.repeats;
            }
            state.seen.insert(
                key,
                Seen {
                    first_at: now,
                    repeats: 0,
                },
            );
            if state.seen.len() > MAX_TRACKED_NOTIFICATIONS
                && let Some(oldest) = state.seen.oldest()
            {
                state.seen.remove(&oldest);
            }
        }
        let route = match routes.get(n.severity) {
            NotificationRoute::None => {
                return suppress(SuppressionReason::RouteNone, n, 0);
            }
            NotificationRoute::Toast => DeliveryRoute::Toast,
            NotificationRoute::Desktop => DeliveryRoute::Desktop,
            NotificationRoute::Both => DeliveryRoute::Both,
        };
        let id = state.next_id;
        state.next_id += 1;
        NotificationEvent::Delivered(DeliveredNotification {
            id,
            notification: n,
            route,
            position,
            at: now,
            suppressed_repeats,
        })
    }
}

/// Drops expired entries: those without repeats, or every expired one while the map is more
/// than half full (the size is re-read after each removal, as the TS loop over a live `Map`).
fn prune(seen: &mut SeenMap, now: u64, window: u64) {
    for key in seen.keys_in_order() {
        let Some(v) = seen.get_mut(&key).copied() else {
            continue;
        };
        if now.saturating_sub(v.first_at) >= window
            && (v.repeats == 0 || seen.len() > MAX_TRACKED_NOTIFICATIONS / 2)
        {
            seen.remove(&key);
        }
    }
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
