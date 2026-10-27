//! Port of `settings/index.test.ts` (the module half; the package-barrel half belongs to
//! `gitaverse-application`) and of `settings/settings.type.test.ts` (type-level tests: in Rust
//! they hold when this file compiles; the `@ts-expect-error` misuse checks are compile errors
//! in Rust and have no runtime form).

#![allow(clippy::unwrap_used, reason = "test assertions")]

use std::any::TypeId;
use std::future::Future;

use gitaverse_app_settings::{
    CommitTemplate, DetectedEditor, EditorDetector, ExternalToolsService, Notification,
    NotificationRoutes, NotificationService, Profile, ProfileService, ResolvedSetting, Setting,
    SettingsReadOptions, SettingsService, SettingsWriteOptions, TOOL_KINDS, ToolKind,
    ToolSelection, UiAvatarStyle, setting,
};
use gitaverse_kernel::{CallOptions, Result};

fn value_type<T: 'static>(_: Setting<T>) -> TypeId {
    TypeId::of::<T>()
}

mod module_barrel {
    use super::*;

    #[test]
    fn exports_the_services_of_the_plan() {
        let names = [
            std::any::type_name::<SettingsService>(),
            std::any::type_name::<ProfileService>(),
            std::any::type_name::<ExternalToolsService>(),
            std::any::type_name::<EditorDetector>(),
            std::any::type_name::<NotificationService>(),
        ];
        for (name, expected) in names.iter().zip([
            "SettingsService",
            "ProfileService",
            "ExternalToolsService",
            "EditorDetector",
            "NotificationService",
        ]) {
            assert!(name.ends_with(expected), "{name}");
            assert!(name.starts_with("gitaverse_app_settings::"), "{name}");
        }
    }
}

mod typed_settings {
    use super::*;

    #[test]
    fn setting_value_maps_each_key_to_its_value_type() {
        assert_eq!(value_type(setting::UI_THEME), TypeId::of::<String>());
        assert_eq!(value_type(setting::UI_THEME_SYNC), TypeId::of::<bool>());
        assert_eq!(
            value_type(setting::UI_AVATARS),
            TypeId::of::<UiAvatarStyle>()
        );
        assert_eq!(
            value_type(setting::TOOLS_EDITOR),
            TypeId::of::<ToolSelection>()
        );
        assert_eq!(
            value_type(setting::COMMIT_TEMPLATES),
            TypeId::of::<Vec<CommitTemplate>>()
        );
        assert_eq!(
            value_type(setting::COMMIT_DEFAULT_TEMPLATE_ID),
            TypeId::of::<Option<String>>()
        );
        assert_eq!(
            value_type(setting::NOTIFICATIONS_ROUTES),
            TypeId::of::<NotificationRoutes>()
        );
    }

    /// Never called: it only exists to be type-checked.
    #[allow(dead_code, reason = "type-level test")]
    fn reads(
        s: &SettingsService,
    ) -> (
        String,
        u64,
        impl Future<Output = Result<()>> + '_,
        ResolvedSetting<String>,
    ) {
        let read = SettingsReadOptions::default();
        let theme: String = s.get(setting::UI_THEME, &read);
        let window: u64 = s.get(setting::NOTIFICATIONS_DEDUPE_WINDOW_MS, &read);
        let resolved = s.get_resolved(setting::UI_THEME, &read);
        let saved = async move {
            s.set(
                setting::UI_THEME_SYNC,
                &true,
                &SettingsWriteOptions::default(),
            )
            .await
        };
        (theme, window, saved, resolved)
    }

    #[test]
    fn get_returns_the_value_type_and_set_takes_it() {
        // `reads` type-checks the value types of `get`, `get_resolved` and `set`.
        let _ = reads;
    }

    /// Never called: it only exists to be type-checked.
    #[allow(dead_code, reason = "type-level test")]
    async fn interfaces(
        profiles: &ProfileService,
        editors: &EditorDetector,
        notifications: &NotificationService,
        n: &Notification,
    ) {
        let list: Vec<Profile> = profiles.list();
        let switched: Result<Profile> = profiles.switch("x", &CallOptions::default()).await;
        let detected: Result<Vec<DetectedEditor>> = editors.detect(&CallOptions::default()).await;
        let notified: () = notifications.notify(n);
        drop((list, switched, detected, notified));
    }

    #[test]
    fn exposes_the_interfaces_of_the_plan() {
        let _ = interfaces;
        assert_eq!(
            TOOL_KINDS.map(ToolKind::as_str),
            ["diff", "merge", "editor", "terminal", "fileManager"]
        );
    }
}
