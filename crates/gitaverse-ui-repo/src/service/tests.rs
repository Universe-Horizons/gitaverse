//! Port of `apps/desktop/electron/repo/service.test.ts`, plus the pure helpers of the service.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: the assertions read as the TS ones"
)]

use std::collections::BTreeMap;

use gitaverse_api::MessageDto;
use gitaverse_ui_model::{DiffLine, Hunk, LineKind};

use super::*;

fn added(n: u32, text: &str) -> DiffLine {
    DiffLine {
        kind: LineKind::Add,
        old: None,
        new: Some(n),
        text: text.to_owned(),
    }
}

// --- bodyWithoutTrailers ------------------------------------------------------------------------

#[test]
fn drops_a_final_block_of_trailers() {
    assert_eq!(
        body_without_trailers(
            "Explains the change.\n\nMore detail.\n\nCo-Authored-By: Claude <noreply@anthropic.com>\nClaude-Session: https://claude.ai/x\n",
        ),
        "Explains the change.\n\nMore detail."
    );
}

#[test]
fn keeps_a_body_without_trailers_and_a_paragraph_that_only_looks_like_one_line_of_prose() {
    assert_eq!(
        body_without_trailers("Just text.\n\nSecond paragraph."),
        "Just text.\n\nSecond paragraph."
    );
    assert_eq!(
        body_without_trailers("Note: this is prose,\nnot a trailer block"),
        "Note: this is prose,\nnot a trailer block"
    );
}

#[test]
fn a_body_made_only_of_trailers_becomes_empty() {
    assert_eq!(
        body_without_trailers("Signed-off-by: Ana <ana@example.dev>"),
        ""
    );
    assert_eq!(body_without_trailers(""), "");
}

// --- addedFileHunk ------------------------------------------------------------------------------

#[test]
fn turns_a_text_file_into_one_all_added_hunk() {
    assert_eq!(
        added_file_hunk("a\r\nb\n"),
        vec![Hunk {
            h: "@@ -0,0 +1,2 @@".to_owned(),
            lines: vec![added(1, "a"), added(2, "b")],
        }]
    );
    assert_eq!(added_file_hunk(""), Vec::<Hunk>::new());
}

// --- Rust additions -----------------------------------------------------------------------------

#[test]
fn splits_paragraphs_on_blank_lines_like_the_regex() {
    assert_eq!(paragraphs("a\n\nb"), ["a", "b"]);
    // Whitespace-only lines are blank; the separator runs to the last newline of the run.
    assert_eq!(paragraphs("a\n  \n \n  b"), ["a", "  b"]);
    assert_eq!(paragraphs("a\nb"), ["a\nb"]);
    assert_eq!(paragraphs(""), [""]);
    assert!(is_trailer("Signed-off-by: Ana"));
    assert!(!is_trailer("Note:prose"));
    assert!(!is_trailer("1x: y"));
    assert!(!is_trailer("Has space: y"));
}

#[test]
fn renders_message_placeholders_like_render_message() {
    let mut params = BTreeMap::new();
    params.insert("name".to_owned(), "main".into());
    params.insert("count".to_owned(), 3.into());
    params.insert("ratio".to_owned(), 1.5.into());
    let m = MessageDto {
        key: "k".to_owned(),
        fallback: "Branch {name}: {count} of {ratio}, {missing} and {not closed".to_owned(),
        params: Some(params),
    };
    assert_eq!(
        render_message(&m),
        "Branch main: 3 of 1.5, {missing} and {not closed"
    );
    let plain = MessageDto {
        key: "k".to_owned(),
        fallback: "No {params}".to_owned(),
        params: None,
    };
    assert_eq!(render_message(&plain), "No {params}");
}

#[test]
fn line_counts_follow_the_all_added_hunk() {
    for text in ["", "a", "a\n", "a\nb", "a\nb\n", "a\r\nb\r\n", "\n"] {
        let hunk_lines = added_file_hunk(text).first().map_or(0, |h| h.lines.len());
        assert_eq!(
            usize::try_from(line_count(text)).unwrap(),
            hunk_lines,
            "{text:?}"
        );
    }
}

#[test]
fn the_layers_setting_reads_name_and_patterns_and_skips_other_shapes() {
    let v = JsonValue::Array(vec![
        JsonValue::object([
            ("name", JsonValue::String("UI".to_owned())),
            (
                "patterns",
                JsonValue::Array(vec![JsonValue::String("ui/**".to_owned())]),
            ),
        ]),
        JsonValue::String("junk".to_owned()),
        JsonValue::object([("name", JsonValue::String("No patterns".to_owned()))]),
    ]);
    assert_eq!(
        layers_of(&v),
        vec![("UI".to_owned(), vec!["ui/**".to_owned()])]
    );
    assert_eq!(layers_of(&JsonValue::Null), Vec::new());
}

// --- profiles (F-141) ---------------------------------------------------------------------------

mod profile_helpers {
    use gitaverse_api_productivity::ProfileDto;
    use gitaverse_application::{ProfileIdentity, ProfileSigningFormat};
    use gitaverse_domain::{ConfigEntry, ConfigScope};
    use gitaverse_ui_model::{
        GitIdentity, ProfileEdit, ProfileField, RepoIdentityOverride, SigningChoice,
    };
    use serde_json::{Map, Value, json};

    use super::super::profile::{
        global_identity, profile_patch, profile_save_error, profile_view, repo_override,
    };
    use super::*;

    fn dto(code: ErrorCode, key: &str, fallback: &str, params: Value, details: Value) -> ErrorDto {
        let params = match params {
            Value::Object(m) if !m.is_empty() => Some(m.into_iter().collect()),
            _ => None,
        };
        let details = match details {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        ErrorDto {
            code,
            message: MessageDto {
                key: key.to_owned(),
                fallback: fallback.to_owned(),
                params,
            },
            retryable: false,
            details,
        }
    }

    fn field_of(e: &ErrorDto) -> Option<ProfileField> {
        profile_save_error(e).field
    }

    fn identity_issue(reason: &str) -> ErrorDto {
        dto(
            ErrorCode::InvalidArgument,
            "error.settings.profile-field",
            "The profile {what} is not valid: {reason}",
            json!({ "what": "identity", "reason": reason }),
            json!({}),
        )
    }

    fn invalid_params(path: &str, message: &str) -> ErrorDto {
        dto(
            ErrorCode::InvalidArgument,
            "error.api.invalidParams",
            "Invalid parameters for {method}: {fields}.",
            json!({ "method": "profiles.update", "fields": path }),
            json!({ "issues": [{ "path": path, "code": "custom", "message": message }] }),
        )
    }

    #[test]
    fn name_errors_belong_to_the_display_name() {
        let e = dto(
            ErrorCode::InvalidArgument,
            "error.settings.profile-name",
            "A profile needs a name of 1 to 100 characters.",
            json!({}),
            json!({}),
        );
        let mapped = profile_save_error(&e);
        assert_eq!(mapped.field, Some(ProfileField::DisplayName));
        assert_eq!(
            mapped.message,
            "A profile needs a name of 1 to 100 characters."
        );
        let dup = dto(
            ErrorCode::InvalidArgument,
            "error.settings.duplicate-profile",
            "A profile named \"{name}\" already exists.",
            json!({ "name": "Work" }),
            json!({}),
        );
        assert_eq!(field_of(&dup), Some(ProfileField::DisplayName));
        assert_eq!(
            profile_save_error(&dup).message,
            "A profile named \"Work\" already exists."
        );
    }

    #[test]
    fn identity_errors_belong_to_the_field_their_reason_names() {
        assert_eq!(
            field_of(&identity_issue("name: control characters are not allowed")),
            Some(ProfileField::GitName)
        );
        let email = identity_issue("email: not an email address");
        assert_eq!(field_of(&email), Some(ProfileField::GitEmail));
        assert_eq!(
            profile_save_error(&email).message,
            "The profile identity is not valid: email: not an email address"
        );
        assert_eq!(
            field_of(&identity_issue(
                "signingKey: String must contain at most 512 character(s)"
            )),
            Some(ProfileField::SigningKey)
        );
        for (reason, field) in [
            (
                "sshPrivateKey: a .pub file is a public key",
                ProfileField::SshPrivateKey,
            ),
            (
                "sshPublicKey: not a .pub file or a public key line",
                ProfileField::SshPublicKey,
            ),
            (
                "signingFormat: signing with SSH needs an SSH key",
                ProfileField::Signing,
            ),
        ] {
            assert_eq!(field_of(&identity_issue(reason)), Some(field), "{reason}");
        }
        let avatar = dto(
            ErrorCode::InvalidArgument,
            "error.settings.profile-field",
            "The profile {what} is not valid: {reason}",
            json!({ "what": "avatar", "reason": "url: not an http(s) URL" }),
            json!({}),
        );
        assert_eq!(field_of(&avatar), None);
    }

    #[test]
    fn parameter_issues_belong_to_the_field_of_their_path() {
        assert_eq!(
            field_of(&invalid_params(
                "patch.name",
                "String must contain at most 100 character(s)"
            )),
            Some(ProfileField::DisplayName)
        );
        let email = profile_save_error(&invalid_params(
            "patch.identity",
            "email: not an email address",
        ));
        assert_eq!(email.field, Some(ProfileField::GitEmail));
        assert_eq!(
            email.message,
            "The profile identity is not valid: email: not an email address"
        );
        assert_eq!(
            field_of(&invalid_params("patch.identity", "name: x")),
            Some(ProfileField::GitName)
        );
        let other = profile_save_error(&invalid_params("id", "bad id"));
        assert_eq!(other.field, None);
        assert_eq!(other.message, "Invalid parameters for profiles.update: id.");
    }

    #[test]
    fn sync_errors_belong_to_the_check_box_and_the_rest_to_no_field() {
        for key in ["error.settings.identity", "error.settings.sync-unavailable"] {
            let e = dto(ErrorCode::InvalidArgument, key, "x", json!({}), json!({}));
            assert_eq!(field_of(&e), Some(ProfileField::Sync), "{key}");
        }
        let io = dto(
            ErrorCode::Io,
            "error.readEngine.config.locked",
            "The configuration file is locked by another process.",
            json!({}),
            json!({}),
        );
        assert_eq!(field_of(&io), None);
        let git = dto(
            ErrorCode::GitFailed,
            "error.git.failed",
            "git failed",
            json!({}),
            json!({}),
        );
        assert_eq!(field_of(&git), None);
    }

    fn entry(key: &str, value: &str, scope: ConfigScope) -> ConfigEntry {
        ConfigEntry {
            key: key.to_owned(),
            value: value.to_owned(),
            scope,
            origin: String::new(),
        }
    }

    #[test]
    fn the_global_identity_is_the_last_global_entry_of_each_key() {
        let entries = [
            entry("user.name", "System Name", ConfigScope::System),
            entry("user.name", "First", ConfigScope::Global),
            entry("User.Name", "Alex Example", ConfigScope::Global),
            entry("user.email", "alex@example.com", ConfigScope::Global),
            entry("user.email", "alex@repo.example", ConfigScope::Local),
            entry("user.signingKey", "ABC123", ConfigScope::Global),
        ];
        assert_eq!(
            global_identity(&entries),
            GitIdentity {
                name: Some("Alex Example".to_owned()),
                email: Some("alex@example.com".to_owned()),
                signing_key: Some("ABC123".to_owned()),
            }
        );
        assert_eq!(global_identity(&[]), GitIdentity::default());
    }

    #[test]
    fn a_repository_overrides_with_its_local_or_worktree_entries() {
        let entries = [
            entry("user.name", "Alex Example", ConfigScope::Global),
            entry("user.email", "alex@example.com", ConfigScope::Global),
            entry("user.email", "alex@repo.example", ConfigScope::Local),
            entry("user.email", "alex@tree.example", ConfigScope::Worktree),
        ];
        assert_eq!(
            repo_override(&entries),
            Some(RepoIdentityOverride {
                name: None,
                email: Some("alex@tree.example".to_owned()),
            })
        );
        assert_eq!(repo_override(&entries[..2]), None);
    }

    #[test]
    fn the_patch_trims_and_unsets_blank_fields_and_keeps_the_avatar() {
        let patch = profile_patch(&ProfileEdit {
            display_name: "  Alex Example ".to_owned(),
            git_name: " Alex ".to_owned(),
            git_email: "alex@example.com".to_owned(),
            signing_key: "   ".to_owned(),
            gitconfig_sync: true,
            ..ProfileEdit::default()
        });
        assert_eq!(patch.name.as_deref(), Some("Alex Example"));
        let identity = patch.identity.unwrap();
        assert_eq!(identity.name.as_deref(), Some("Alex"));
        assert_eq!(identity.email.as_deref(), Some("alex@example.com"));
        assert_eq!(identity.signing_key, None);
        assert_eq!(patch.gitconfig_sync, Some(true));
        assert!(patch.avatar.is_none() && patch.integrations.is_none());
        assert!(patch.preferences.is_none());
    }

    fn ssh_edit(signing: SigningChoice) -> ProfileEdit {
        ProfileEdit {
            display_name: "Alex".to_owned(),
            signing_key: " 3AA5C34371567BD2 ".to_owned(),
            ssh_private_key: " /home/alex/.ssh/id_ed25519 ".to_owned(),
            ssh_public_key: "/home/alex/.ssh/id_ed25519.pub".to_owned(),
            signing,
            ..ProfileEdit::default()
        }
    }

    #[test]
    fn the_patch_stores_the_signing_choice_and_keeps_the_ssh_paths() {
        let identity = |c| profile_patch(&ssh_edit(c)).identity.unwrap();
        let none = identity(SigningChoice::None);
        assert_eq!((none.signing_format, none.signing_key), (None, None));
        assert_eq!(
            none.ssh_private_key.as_deref(),
            Some("/home/alex/.ssh/id_ed25519")
        );
        let ssh = identity(SigningChoice::SshKey);
        assert_eq!(ssh.signing_format, Some(ProfileSigningFormat::Ssh));
        assert_eq!(ssh.signing_key, None);
        assert_eq!(
            ssh.ssh_public_key.as_deref(),
            Some("/home/alex/.ssh/id_ed25519.pub")
        );
        let gpg = identity(SigningChoice::GpgKey);
        assert_eq!(gpg.signing_format, Some(ProfileSigningFormat::Openpgp));
        assert_eq!(gpg.signing_key.as_deref(), Some("3AA5C34371567BD2"));
        let blank = profile_patch(&ProfileEdit {
            ssh_private_key: "  ".to_owned(),
            ..ssh_edit(SigningChoice::None)
        });
        assert_eq!(blank.identity.unwrap().ssh_private_key, None);
    }

    fn dto_with(identity: ProfileIdentity) -> ProfileDto {
        ProfileDto {
            id: "default".to_owned(),
            name: "Alex Example".to_owned(),
            identity,
            avatar: gitaverse_application::ProfileAvatar::Initials,
            integrations: Vec::new(),
            preferences: BTreeMap::new(),
            tab_count: 0,
            gitconfig_sync: true,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn the_view_reads_the_signing_choice_and_the_ssh_paths() {
        let view = |identity| profile_view(&dto_with(identity), GitIdentity::default());
        let ssh = view(ProfileIdentity {
            signing_format: Some(ProfileSigningFormat::Ssh),
            ssh_private_key: Some("/k/id".to_owned()),
            ssh_public_key: Some("/k/id.pub".to_owned()),
            ..ProfileIdentity::default()
        });
        assert_eq!(ssh.signing, SigningChoice::SshKey);
        assert_eq!(ssh.ssh_private_key.as_deref(), Some("/k/id"));
        assert_eq!(ssh.ssh_public_key.as_deref(), Some("/k/id.pub"));
        let gpg = view(ProfileIdentity {
            signing_format: Some(ProfileSigningFormat::Openpgp),
            signing_key: Some("K".to_owned()),
            ..ProfileIdentity::default()
        });
        assert_eq!(gpg.signing, SigningChoice::GpgKey);
        assert_eq!(gpg.identity.signing_key.as_deref(), Some("K"));
        // A profile saved before the signing format: its key is shown as the GPG key id.
        let legacy = view(ProfileIdentity {
            signing_key: Some("K".to_owned()),
            ..ProfileIdentity::default()
        });
        assert_eq!(legacy.signing, SigningChoice::GpgKey);
        assert_eq!(
            view(ProfileIdentity::default()).signing,
            SigningChoice::None
        );
    }

    #[test]
    fn the_ssh_key_dtos_map_to_the_editor_types() {
        use gitaverse_api_local::{
            SshKeyDto, SshKeyFileCheckDto, SshKeyFileKindDto, SshKeyFilesDto,
        };
        use gitaverse_ui_model::SshKeyFileKind;

        use super::super::ssh_keys::{ssh_key_choice, ssh_key_files};
        let choice = ssh_key_choice(&SshKeyDto {
            path: "/h/.ssh/id.pub".to_owned(),
            name: "id".to_owned(),
            key_type: "ssh-ed25519".to_owned(),
            key: "AAAA".to_owned(),
            comment: "alex@example.com".to_owned(),
            public_key: "ssh-ed25519 AAAA alex@example.com".to_owned(),
            private_key: Some("/h/.ssh/id".to_owned()),
        });
        assert_eq!(choice.public_key, "/h/.ssh/id.pub");
        assert_eq!(choice.private_key.as_deref(), Some("/h/.ssh/id"));
        assert_eq!(choice.key_type, "ssh-ed25519");
        let files = ssh_key_files(&SshKeyFilesDto {
            private_key: Some(SshKeyFileCheckDto {
                path: "/h/.ssh/id".to_owned(),
                kind: SshKeyFileKindDto::PrivateKey,
                key_type: None,
                comment: None,
            }),
            public_key: Some(SshKeyFileCheckDto {
                path: "/h/.ssh/other.pub".to_owned(),
                kind: SshKeyFileKindDto::NotAKey,
                key_type: None,
                comment: None,
            }),
            sibling_private: None,
            sibling_public: Some("/h/.ssh/id.pub".to_owned()),
            same_key: Some(false),
        });
        assert_eq!(files.private_key.unwrap().kind, SshKeyFileKind::PrivateKey);
        assert_eq!(files.public_key.unwrap().kind, SshKeyFileKind::NotAKey);
        assert_eq!(files.sibling_public.as_deref(), Some("/h/.ssh/id.pub"));
        assert_eq!(files.same_key, Some(false));
    }

    #[test]
    fn the_model_initials_follow_the_bridge_rule() {
        for name in [
            "Alex Example",
            "alex",
            "alex.q.example",
            "  ",
            "x-y_z",
            "ñandú Ñu",
        ] {
            assert_eq!(
                gitaverse_ui_model::profile::initials_of(name),
                crate::layout::initials_of(name),
                "{name}"
            );
        }
    }
}

// --- the saved session (Rust addition, F-020) --------------------------------------------------

mod session {
    use gitaverse_application::{BoardView, OpenTabKind};
    use gitaverse_ui_model::{
        Board, DiffMode, FileArea, FileSource, FileStatus, ImaginationTabState, RepoTabState,
        SelectedFile, SessionLayout, SessionState, SessionTab, SessionTabKind, SizeBy, ThemeKind,
        WindowGeometry, WindowMode,
    };

    use super::super::{
        geometry_of, imagination_state_of, imagination_view_of, open_tabs_of, session_layout_of,
        session_tabs_of, window_geometry_of, window_layout_of, writes_for,
    };

    fn every_kind() -> SessionState {
        let mut repo = SessionTab::new(SessionTabKind::Repo, Some("/home/ana/shop"));
        repo.repo = Some(RepoTabState {
            selection: Some("a1b2c3d4e5".to_owned()),
            file: Some(SelectedFile {
                p: "src/cart.rs".to_owned(),
                s: FileStatus::Modified,
                src: FileSource::Wip,
                area: Some(FileArea::Staged),
            }),
            board: Board::Tour,
            summary: "Fix totals".to_owned(),
            description: "Body".to_owned(),
            amend: true,
            search: "cart".to_owned(),
        });
        let mut sketch = SessionTab::new(SessionTabKind::Imagination, Some("/home/ana/shop"));
        sketch.imagination = Some(ImaginationTabState {
            drawing: Some(".imagination/moon/drawing.json".to_owned()),
            page: 3,
            zoom: Some(1.5),
            rotation: std::f32::consts::FRAC_PI_2,
            pan: (12.0, -40.0),
        });
        SessionState {
            tabs: vec![
                repo,
                sketch,
                SessionTab::new(SessionTabKind::Folder, Some("/home/ana/notes")),
                SessionTab::new(SessionTabKind::Start, None),
                SessionTab::new(SessionTabKind::Demo, None),
                SessionTab::new(SessionTabKind::Imagination, None),
            ],
            active: Some(2),
            layout: SessionLayout::default(),
            window: None,
        }
    }

    #[test]
    fn tabs_of_every_kind_round_trip() {
        let s = every_kind();
        let (tabs, active) = open_tabs_of(&s);
        assert_eq!(active, Some(2));
        let kinds: Vec<OpenTabKind> = tabs.iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            [
                OpenTabKind::Repo,
                OpenTabKind::Imagination,
                OpenTabKind::Folder,
                OpenTabKind::Start,
                OpenTabKind::Demo,
                OpenTabKind::Imagination
            ]
        );
        assert_eq!(tabs[3].repo_path, "");
        assert_eq!(tabs[5].repo_path, "");
        let orders: Vec<u64> = tabs.iter().map(|t| t.order).collect();
        assert_eq!(orders, [0, 1, 2, 3, 4, 5]);
        let view = tabs[0].view.as_ref().unwrap().repo.as_ref().unwrap();
        assert_eq!(view.board, BoardView::Tour);
        assert!(tabs.iter().all(|t| t.validate().is_ok()));
        let (back, active) = session_tabs_of(&tabs, Some(2));
        assert_eq!(active, Some(2));
        assert_eq!(back.len(), s.tabs.len());
        for (a, b) in back.iter().zip(&s.tabs) {
            assert_eq!((a.kind, &a.path), (b.kind, &b.path));
        }
        assert_eq!(back[0].repo, s.tabs[0].repo);
        let sketch = back[1].imagination.clone().unwrap();
        assert_eq!(sketch.page, 3);
        assert_eq!(sketch.zoom, Some(1.5));
        assert!((sketch.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
        assert_eq!(sketch.pan, (12.0, -40.0));
        // An index out of range is no active tab.
        assert_eq!(session_tabs_of(&tabs, Some(9)).1, None);
    }

    #[test]
    fn a_second_spelling_of_one_path_is_left_out_and_the_active_index_follows() {
        let tab = |kind, path| SessionTab::new(kind, Some(path));
        let s = SessionState {
            tabs: vec![
                tab(SessionTabKind::Folder, "C:\\Work\\Notes"),
                tab(SessionTabKind::Imagination, "C:\\Work\\Notes"),
                tab(SessionTabKind::Repo, "/home/ana/shop"),
                tab(SessionTabKind::Folder, "c:/work/notes/"),
                tab(SessionTabKind::Repo, "/home/ana/shop/"),
            ],
            active: Some(3),
            layout: SessionLayout::default(),
            window: None,
        };
        let (tabs, active) = open_tabs_of(&s);
        let paths: Vec<&str> = tabs.iter().map(|t| t.repo_path.as_str()).collect();
        // A repository and its Imagination tab share a path; two folder tabs of one do not.
        assert_eq!(
            paths,
            ["C:\\Work\\Notes", "C:\\Work\\Notes", "/home/ana/shop"]
        );
        assert_eq!(active, Some(0));
        let orders: Vec<u64> = tabs.iter().map(|t| t.order).collect();
        assert_eq!(orders, [0, 1, 2]);
        // An active tab after a left-out one keeps pointing at itself.
        let s = SessionState {
            active: Some(2),
            ..s
        };
        assert_eq!(open_tabs_of(&s).1, Some(2));
    }

    #[test]
    fn values_out_of_range_are_clamped_into_what_the_app_state_takes() {
        let v = imagination_view_of(&ImaginationTabState {
            drawing: Some(String::new()),
            page: 50_000,
            zoom: Some(100.0),
            rotation: 7.0 * std::f32::consts::PI,
            pan: (5.0e7, -5.0e7),
        });
        assert_eq!(v.drawing, None);
        assert_eq!(v.page, 10_000);
        assert_eq!(v.zoom_milli, Some(32_000));
        assert!(v.rotation_mdeg.abs() < 360_000);
        assert_eq!(v.rotation_mdeg, 180_000);
        assert_eq!(v.pan, [1_000_000, -1_000_000]);
        let small = imagination_view_of(&ImaginationTabState {
            zoom: Some(0.001),
            ..ImaginationTabState::default()
        });
        assert_eq!(small.zoom_milli, Some(50));
        assert_eq!(imagination_state_of(&small).zoom, Some(0.05));
        // A selection that is not an object id and an over-long draft.
        let mut s = every_kind();
        if let Some(r) = s.tabs[0].repo.as_mut() {
            r.selection = Some("not-hex".to_owned());
            r.summary = "é".repeat(2000);
        }
        let (tabs, _) = open_tabs_of(&s);
        let view = tabs[0].view.as_ref().unwrap().repo.as_ref().unwrap();
        assert_eq!(view.selection, None);
        assert_eq!(view.commit_summary.chars().count(), 1024);
        assert!(tabs[0].validate().is_ok());
        let g = geometry_of(&WindowGeometry {
            x: -1920.4,
            y: 10.6,
            width: 50.0,
            height: 1.0e7,
            mode: WindowMode::Fullscreen,
            display: Some("x".repeat(80)),
        });
        assert_eq!((g.x, g.y, g.width, g.height), (-1920, 11, 200, 100_000));
        assert_eq!(g.display, None);
        assert!(g.validate().is_ok());
        assert_eq!(window_geometry_of(&g).mode, WindowMode::Fullscreen);
    }

    #[test]
    fn the_layout_maps_both_ways() {
        let mut layout = SessionLayout {
            theme: ThemeKind::HighContrast,
            left_open: false,
            right_open: true,
            bottom_open: false,
            left_width: Some(300.0),
            right_width: None,
            bottom_height: Some(240.0),
            diff_mode: DiffMode::Split,
            ws: true,
            list_tree: false,
            zoom: 1.25,
            size_by: SizeBy::Uniform,
            ..SessionLayout::default()
        };
        layout.collapsed.insert("Tags".to_owned(), true);
        let saved = window_layout_of(&layout);
        assert_eq!(saved.graph_zoom_milli, 1250);
        assert!(saved.validate().is_ok());
        assert_eq!(session_layout_of(&saved), layout);
        let wild = SessionLayout {
            zoom: 400.0,
            left_width: Some(-5.0),
            right_width: Some(1.0e9),
            bottom_height: Some(199.6),
            ..SessionLayout::default()
        };
        let saved = window_layout_of(&wild);
        assert_eq!(saved.graph_zoom_milli, 10_000);
        assert_eq!(
            (saved.left_width, saved.right_width, saved.bottom_height),
            (Some(1), Some(100_000), Some(200))
        );
        assert!(saved.validate().is_ok());
    }

    #[test]
    fn only_the_documents_that_changed_are_written() {
        let s = every_kind();
        assert_eq!(writes_for(&s, None), (true, true));
        assert_eq!(writes_for(&s, Some(&s)), (false, false));
        let mut theme = s.clone();
        theme.layout.theme = ThemeKind::Light;
        assert_eq!(writes_for(&theme, Some(&s)), (false, true));
        let mut moved = s.clone();
        moved.active = Some(0);
        assert_eq!(writes_for(&moved, Some(&s)), (true, false));
        let mut window = s.clone();
        window.window = Some(WindowGeometry {
            width: 1300.0,
            height: 800.0,
            ..WindowGeometry::default()
        });
        assert_eq!(writes_for(&window, Some(&s)), (false, true));
        // A pan below a pixel is the same stored value.
        let mut jitter = s.clone();
        if let Some(v) = jitter.tabs[1].imagination.as_mut() {
            v.pan.0 += 0.2;
        }
        assert_eq!(writes_for(&jitter, Some(&s)), (false, false));
    }
}

// --- What's new (F-148) ---------------------------------------------------------------------

#[test]
fn seen_notes_map_to_hex_and_back_and_bad_ids_are_dropped() {
    use gitaverse_application::{SeenEntry, WhatsNewSeen};
    use gitaverse_ui_model::{EntryId, SeenNotes};
    let seen = SeenNotes {
        build: "0.0.0+0123456789ab".to_owned(),
        recorded_at_ms: 1_700_000_000_000,
        entries: [
            (EntryId(0xff), 0x0123_4567_89ab_cdef),
            (EntryId(u64::MAX), 0),
        ]
        .into_iter()
        .collect(),
        last_shown: vec![EntryId(0xff)],
    };
    let stored = whats_new_seen_of(&seen);
    assert_eq!(stored.entries[0].id, "00000000000000ff");
    assert_eq!(stored.entries[0].content, "0123456789abcdef");
    assert_eq!(stored.entries[1].id, "ffffffffffffffff");
    assert_eq!(stored.last_shown, ["00000000000000ff"]);
    assert!(stored.validate().is_ok());
    assert_eq!(seen_notes_of(&stored), seen);
    let bad = WhatsNewSeen {
        entries: vec![
            SeenEntry {
                id: "xyz".to_owned(),
                content: "0123456789abcdef".to_owned(),
            },
            SeenEntry {
                id: "00000000000000aa".to_owned(),
                content: "short".to_owned(),
            },
        ],
        last_shown: vec!["00000000000000FF".to_owned(), "00000000000000ff".to_owned()],
        ..stored
    };
    let read = seen_notes_of(&bad);
    assert!(read.entries.is_empty());
    assert_eq!(read.last_shown, [EntryId(0xff)]);
}
