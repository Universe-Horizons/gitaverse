//! Port of `settings/notification-service.test.ts`.

use std::sync::Mutex;

use gitaverse_kernel::{Release, Secret};
use gitaverse_testing::{FakeClock, RecordingLogger};
use proptest::prelude::*;
use serde_json::json;

use super::*;
use crate::model::{NotificationPosition, NotificationRoute, NotificationRoutes};
use crate::settings_service::SettingsWriteOptions;
use crate::test_support::{SettingsHarness, harness, o, run};
use NotificationSeverity::{Error, Info, Success, Warning};

type Suppressed = (SuppressionReason, Notification, u64);

struct T {
    h: SettingsHarness,
    service: Arc<NotificationService>,
    delivered: Arc<Mutex<Vec<DeliveredNotification>>>,
    suppressed: Arc<Mutex<Vec<Suppressed>>>,
    _sub: Release,
}

impl T {
    fn clock(&self) -> &FakeClock {
        &self.h.clock
    }

    fn delivered(&self) -> Vec<DeliveredNotification> {
        self.delivered.lock().unwrap().clone()
    }

    fn suppressed(&self) -> Vec<Suppressed> {
        self.suppressed.lock().unwrap().clone()
    }

    fn reasons(&self) -> Vec<SuppressionReason> {
        self.suppressed().into_iter().map(|s| s.0).collect()
    }

    fn set<V: Serialize>(&self, s: Setting<V>, v: V) {
        run(self.h.settings.set(s, &v, &SettingsWriteOptions::default())).unwrap();
    }

    fn notify(&self, n: &Notification) {
        self.service.notify(n);
    }
}

fn make() -> T {
    let h = harness();
    run(h.settings.load(&o())).unwrap();
    let service = Arc::new(NotificationService::new(
        Arc::clone(&h.settings),
        Arc::clone(&h.clock) as Arc<dyn ClockPort>,
    ));
    let delivered = Arc::new(Mutex::new(Vec::new()));
    let suppressed = Arc::new(Mutex::new(Vec::new()));
    let (d, s) = (Arc::clone(&delivered), Arc::clone(&suppressed));
    let sub = service.events().on(move |e| match e {
        NotificationEvent::Delivered(x) => d.lock().unwrap().push(x.clone()),
        NotificationEvent::Suppressed {
            reason,
            notification,
            repeats,
        } => s
            .lock()
            .unwrap()
            .push((*reason, notification.clone(), *repeats)),
    });
    T {
        h,
        service,
        delivered,
        suppressed,
        _sub: sub,
    }
}

fn n() -> Notification {
    Notification::new(Info, "test", Message::new("msg.hello", "Hello"))
}

fn sev(severity: NotificationSeverity) -> Notification {
    Notification { severity, ..n() }
}

fn msg(key: &'static str, fallback: &str) -> Notification {
    Notification {
        message: Message::new(key, fallback.to_owned()),
        ..n()
    }
}

fn keyed(key: &str) -> Notification {
    Notification {
        dedupe_key: Some(key.to_owned()),
        ..n()
    }
}

use crate::model::Setting;
use serde::Serialize;

fn routes(info: NotificationRoute) -> NotificationRoutes {
    NotificationRoutes {
        info,
        success: NotificationRoute::Toast,
        warning: NotificationRoute::Toast,
        error: NotificationRoute::Both,
    }
}

mod delivery_and_routing {
    use super::*;

    #[test]
    fn delivers_with_the_route_of_the_severity_and_the_configured_position() {
        let t = make();
        t.set(
            setting::UI_NOTIFICATION_POSITION,
            NotificationPosition::TopLeft,
        );
        t.notify(&n());
        t.notify(&Notification {
            severity: Error,
            ..msg("e", "E")
        });
        let d = t.delivered();
        assert_eq!(
            d.iter()
                .map(|d| (d.notification.severity, d.route, d.position))
                .collect::<Vec<_>>(),
            vec![
                (Info, DeliveryRoute::Toast, NotificationPosition::TopLeft),
                (Error, DeliveryRoute::Both, NotificationPosition::TopLeft),
            ]
        );
        assert_eq!(d.iter().map(|d| d.id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(
            d[0].at,
            millis(gitaverse_kernel::TimerSource::now(t.clock()))
        );
    }

    #[test]
    fn route_none_suppresses_with_its_own_reason() {
        let t = make();
        t.set(
            setting::NOTIFICATIONS_ROUTES,
            routes(NotificationRoute::None),
        );
        t.notify(&n());
        assert!(t.delivered().is_empty());
        assert_eq!(t.reasons(), vec![SuppressionReason::RouteNone]);
    }

    #[test]
    fn honours_custom_routes() {
        let t = make();
        t.set(
            setting::NOTIFICATIONS_ROUTES,
            NotificationRoutes {
                info: NotificationRoute::Desktop,
                success: NotificationRoute::Desktop,
                warning: NotificationRoute::Both,
                error: NotificationRoute::Toast,
            },
        );
        t.notify(&n());
        t.notify(&sev(Warning));
        t.notify(&sev(Error));
        assert_eq!(
            t.delivered().iter().map(|d| d.route).collect::<Vec<_>>(),
            vec![
                DeliveryRoute::Desktop,
                DeliveryRoute::Both,
                DeliveryRoute::Toast
            ]
        );
    }
}

mod filters {
    use super::*;

    #[test]
    fn disabled_drops_everything() {
        let t = make();
        t.set(setting::NOTIFICATIONS_ENABLED, false);
        t.notify(&sev(Error));
        assert!(t.delivered().is_empty());
        assert_eq!(t.reasons()[0], SuppressionReason::Disabled);
    }

    #[test]
    fn min_severity() {
        for (min, expected) in [
            (Info, vec![Info, Success, Warning, Error]),
            (Success, vec![Success, Warning, Error]),
            (Warning, vec![Warning, Error]),
            (Error, vec![Error]),
        ] {
            let t = make();
            t.set(setting::NOTIFICATIONS_MIN_SEVERITY, min);
            for severity in NOTIFICATION_SEVERITIES_ALL {
                t.notify(&Notification {
                    severity,
                    ..msg(severity.as_str(), severity.as_str())
                });
            }
            assert_eq!(
                t.delivered()
                    .iter()
                    .map(|d| d.notification.severity)
                    .collect::<Vec<_>>(),
                expected,
                "{min:?}"
            );
            assert!(
                t.reasons()
                    .iter()
                    .all(|r| *r == SuppressionReason::BelowMinimum)
            );
        }
    }

    const NOTIFICATION_SEVERITIES_ALL: [NotificationSeverity; 4] = [Info, Success, Warning, Error];

    #[test]
    fn muted_sources_are_dropped() {
        let t = make();
        t.set(
            setting::NOTIFICATIONS_MUTED_SOURCES,
            vec!["noisy".to_owned()],
        );
        t.notify(&Notification {
            source: "noisy".into(),
            ..n()
        });
        t.notify(&Notification {
            source: "other".into(),
            ..n()
        });
        assert_eq!(
            t.delivered()
                .iter()
                .map(|d| d.notification.source.clone())
                .collect::<Vec<_>>(),
            vec!["other"]
        );
        assert_eq!(t.reasons()[0], SuppressionReason::MutedSource);
    }

    #[test]
    fn settings_changes_apply_to_the_next_notification() {
        let t = make();
        t.notify(&n());
        t.set(setting::NOTIFICATIONS_ENABLED, false);
        t.notify(&msg("other", "x"));
        t.set(setting::NOTIFICATIONS_ENABLED, true);
        t.notify(&msg("third", "x"));
        assert_eq!(t.delivered().len(), 2);
    }

    #[test]
    fn the_profile_layer_can_mute_notifications() {
        let t = make();
        let mut layer = serde_json::Map::new();
        layer.insert("notifications.enabled".into(), json!(false));
        t.h.settings.set_profile_layer(&layer);
        t.notify(&n());
        assert!(t.delivered().is_empty());
    }
}

mod de_duplication {
    use super::*;

    #[test]
    fn suppresses_equal_notifications_inside_the_window_and_counts_them() {
        let t = make();
        t.notify(&n());
        t.clock().advance_ms(1000);
        t.notify(&n());
        t.notify(&n());
        assert_eq!(t.delivered().len(), 1);
        assert_eq!(
            t.suppressed()
                .iter()
                .map(|s| (s.0, s.2))
                .collect::<Vec<_>>(),
            vec![
                (SuppressionReason::Duplicate, 1),
                (SuppressionReason::Duplicate, 2)
            ]
        );
    }

    #[test]
    fn delivers_again_after_the_window_and_reports_the_suppressed_repeats() {
        let t = make();
        t.notify(&n());
        t.notify(&n());
        t.notify(&n());
        t.clock().advance_ms(5000);
        t.notify(&n());
        let repeats = |t: &T| {
            t.delivered()
                .iter()
                .map(|d| d.suppressed_repeats)
                .collect::<Vec<_>>()
        };
        assert_eq!(repeats(&t), vec![0, 2]);
        t.clock().advance_ms(5000);
        t.notify(&n());
        assert_eq!(repeats(&t), vec![0, 2, 0]);
    }

    #[test]
    fn the_window_starts_at_the_delivery_not_at_the_last_duplicate() {
        let t = make();
        t.notify(&n());
        for _ in 0..5 {
            t.clock().advance_ms(1200);
            t.notify(&n());
        }
        assert_eq!(t.delivered().len(), 2);
    }

    #[test]
    fn different_severity_source_message_or_params_are_not_duplicates() {
        let t = make();
        t.notify(&n());
        t.notify(&sev(Warning));
        t.notify(&Notification {
            source: "other".into(),
            ..n()
        });
        t.notify(&Notification {
            message: Message::new("msg.hello", "Hello").with_param("name", "a"),
            ..n()
        });
        t.notify(&Notification {
            message: Message::new("msg.hello", "Hello").with_param("name", "b"),
            ..n()
        });
        assert_eq!(t.delivered().len(), 5);
    }

    #[test]
    fn an_explicit_dedupe_key_groups_different_messages() {
        let t = make();
        t.notify(&Notification {
            dedupe_key: Some("push:/repo".into()),
            ..msg("a", "a")
        });
        t.notify(&Notification {
            dedupe_key: Some("push:/repo".into()),
            ..msg("b", "b")
        });
        t.notify(&keyed("push:/other"));
        assert_eq!(t.delivered().len(), 2);
    }

    #[test]
    fn window_0_disables_de_duplication() {
        let t = make();
        t.set(setting::NOTIFICATIONS_DEDUPE_WINDOW_MS, 0);
        t.notify(&n());
        t.notify(&n());
        assert_eq!(t.delivered().len(), 2);
    }

    #[test]
    fn a_notification_suppressed_by_a_filter_does_not_start_a_window() {
        let t = make();
        t.set(setting::NOTIFICATIONS_MIN_SEVERITY, Error);
        t.notify(&n());
        t.set(setting::NOTIFICATIONS_MIN_SEVERITY, Info);
        t.notify(&n());
        assert_eq!(t.delivered().len(), 1);
    }

    #[test]
    fn a_route_none_notification_still_counts_for_the_window_no_flood_after_re_enabling() {
        let t = make();
        t.set(
            setting::NOTIFICATIONS_ROUTES,
            routes(NotificationRoute::None),
        );
        t.notify(&n());
        t.notify(&n());
        assert_eq!(
            t.reasons(),
            vec![SuppressionReason::RouteNone, SuppressionReason::Duplicate]
        );
    }

    #[test]
    fn reset_forgets_the_state() {
        let t = make();
        t.notify(&n());
        t.service.reset();
        t.notify(&n());
        assert_eq!(t.delivered().len(), 2);
    }

    #[test]
    fn keeps_bounded_state_under_a_flood_of_distinct_notifications() {
        let t = make();
        for i in 0..MAX_TRACKED_NOTIFICATIONS * 3 {
            t.notify(&keyed(&format!("k{i}")));
        }
        assert_eq!(t.delivered().len(), MAX_TRACKED_NOTIFICATIONS * 3);
        // The oldest keys were forgotten, so an old key is delivered again; a recent one is not.
        t.notify(&keyed("k0"));
        t.notify(&keyed(&format!("k{}", MAX_TRACKED_NOTIFICATIONS * 3 - 1)));
        assert_eq!(t.delivered().len(), MAX_TRACKED_NOTIFICATIONS * 3 + 1);
        assert!(lock(&t.service.state).seen.len() <= MAX_TRACKED_NOTIFICATIONS);
    }

    #[test]
    fn expired_entries_are_pruned() {
        let t = make();
        for i in 0..50 {
            t.notify(&keyed(&format!("k{i}")));
        }
        t.clock().advance_ms(10_000);
        t.notify(&keyed("fresh"));
        t.notify(&keyed("k3"));
        assert_eq!(t.delivered().len(), 52);
    }
}

mod safety {
    use super::*;

    #[test]
    fn redacts_secrets_in_messages_and_data_before_listeners_see_them() {
        let t = make();
        let token = Secret::new("ghp_FAKE_TOKEN_0123456789");
        let tok = token.expose();
        let data: BTreeMap<String, DetailValue> = [
            ("password".to_owned(), DetailValue::Text("hunter2".into())),
            (
                "url".to_owned(),
                DetailValue::Text("https://u:p4ss@host/x".into()),
            ),
            (
                "nested".to_owned(),
                DetailValue::Map(
                    [("token".to_owned(), DetailValue::Text(tok.to_owned()))]
                        .into_iter()
                        .collect(),
                ),
            ),
        ]
        .into_iter()
        .collect();
        t.notify(&Notification {
            message: Message::new("x", format!("Push failed for {tok}"))
                .with_param("remote", format!("https://user:{tok}@example.org/r.git")),
            data: Some(data),
            ..n()
        });
        let text = serde_json::to_string(&t.delivered()).unwrap();
        assert!(!text.contains("ghp_FAKE_TOKEN_0123456789"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("p4ss"), "{text}");
        assert_eq!(t.delivered().len(), 1);
    }

    #[test]
    fn never_throws_even_when_a_listener_does_and_keeps_working() {
        let t = make();
        let logger = RecordingLogger::new();
        let _g = logger.install();
        let _boom = t.service.events().on(|e| {
            if matches!(e, NotificationEvent::Delivered(_)) {
                panic!("boom");
            }
        });
        t.notify(&n());
        t.notify(&msg("again", "x"));
        assert_eq!(logger.find("notification listener threw").len(), 2);
        assert_eq!(t.delivered().len(), 2);
    }

    #[test]
    fn handles_huge_and_unicode_messages() {
        let t = make();
        t.notify(&msg("k", &"日本語 \u{1F600} ".repeat(50_000)));
        assert_eq!(t.delivered().len(), 1);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(30))]

        #[test]
        fn is_a_pure_decision_every_notification_ends_up_delivered_or_suppressed_exactly_once(
            items in proptest::collection::vec(
                (0usize..4, 0usize..3, 0u64..=3000),
                0..=40,
            )
        ) {
            const KEYS: [&str; 3] = ["a", "b", "c"];
            const SEVERITIES: [NotificationSeverity; 4] = [Info, Success, Warning, Error];
            let t = make();
            for (s, k, advance) in &items {
                t.clock().advance_ms(*advance);
                t.notify(&Notification { severity: SEVERITIES[*s], ..msg(KEYS[*k], KEYS[*k]) });
            }
            prop_assert_eq!(t.delivered().len() + t.suppressed().len(), items.len());
            let ids: Vec<u64> = t.delivered().iter().map(|d| d.id).collect();
            let mut sorted = ids.clone();
            sorted.sort_unstable();
            prop_assert_eq!(ids, sorted);
        }
    }
}

mod rust_only {
    use super::*;

    #[test]
    fn event_names_and_json_match_ts() {
        let t = make();
        t.notify(&n());
        t.notify(&n());
        let d = t.delivered().remove(0);
        let e = NotificationEvent::Delivered(d.clone());
        assert_eq!(e.name(), "notification.delivered");
        let s = NotificationEvent::Suppressed {
            reason: SuppressionReason::Duplicate,
            notification: n(),
            repeats: 1,
        };
        assert_eq!(s.name(), "notification.suppressed");
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            json!({
                "id": 1,
                "notification": {
                    "severity": "info",
                    "source": "test",
                    "message": { "key": "msg.hello", "fallback": "Hello" }
                },
                "route": "toast",
                "position": "bottom-right",
                "at": d.at,
                "suppressedRepeats": 0
            })
        );
        assert_eq!(
            serde_json::to_value([
                SuppressionReason::Disabled,
                SuppressionReason::BelowMinimum,
                SuppressionReason::MutedSource,
                SuppressionReason::Duplicate,
                SuppressionReason::RouteNone,
            ])
            .unwrap(),
            json!([
                "disabled",
                "below-minimum",
                "muted-source",
                "duplicate",
                "route-none"
            ])
        );
    }

    #[test]
    fn a_listener_may_call_back_into_the_service() {
        let t = make();
        let svc = Arc::downgrade(&t.service);
        let _again = t.service.events().once(move |_| {
            if let Some(s) = svc.upgrade() {
                s.notify(&msg("inner", "inner"));
            }
        });
        t.notify(&n());
        assert_eq!(t.delivered().len(), 2);
    }

    #[test]
    fn service_is_send_and_sync() {
        fn send_sync<X: Send + Sync>() {}
        send_sync::<NotificationService>();
        assert!(format!("{:?}", make().service).contains("NotificationService"));
    }
}
