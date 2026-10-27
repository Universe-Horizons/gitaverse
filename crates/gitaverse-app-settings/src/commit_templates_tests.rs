//! Port of `settings/commit-templates.test.ts`.

use std::collections::HashSet;

use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;

use super::*;
use crate::test_support::{SettingsHarness, code, harness, harness_on, o, run};

fn ctx(branch: Option<&str>, ticket: Option<&str>, date: Option<&str>) -> CommitTemplateContext {
    CommitTemplateContext {
        branch: branch.map(str::to_owned),
        ticket: ticket.map(str::to_owned),
        date: date.map(str::to_owned),
    }
}

fn branch(b: &str) -> CommitTemplateContext {
    ctx(Some(b), None, None)
}

mod ticket_from_branch_ {
    use super::*;

    #[test]
    fn finds_the_ticket() {
        for (branch, ticket) in [
            ("feature/PROJ-123-login", "PROJ-123"),
            ("PROJ-1", "PROJ-1"),
            ("fix_ABC-99_thing", "ABC-99"),
            ("bugfix/AB1-5", "AB1-5"),
            ("two/ONE-1-and-TWO-2", "ONE-1"),
        ] {
            assert_eq!(
                ticket_from_branch(branch).as_deref(),
                Some(ticket),
                "{branch}"
            );
        }
    }

    #[test]
    fn has_no_ticket() {
        for branch in [
            "main",
            "feature/login",
            "proj-123",
            "A-1",
            "TOOLONGKEYWORD-1",
            "PROJ-",
            "xPROJ-1y",
            "12-34",
        ] {
            assert_eq!(ticket_from_branch(branch), None, "{branch}");
        }
    }

    #[test]
    fn bounds_of_the_key_and_number() {
        assert_eq!(
            ticket_from_branch("ABCDEFGHIJ-1").as_deref(),
            Some("ABCDEFGHIJ-1")
        );
        assert_eq!(ticket_from_branch("ABCDEFGHIJK-1"), None);
        assert_eq!(
            ticket_from_branch("AB-123456789").as_deref(),
            Some("AB-123456789")
        );
        assert_eq!(ticket_from_branch("AB-1234567890"), None);
        assert_eq!(ticket_from_branch("é/AB-1").as_deref(), Some("AB-1"));
        assert_eq!(ticket_from_branch("x/AB-1_ CD-2").as_deref(), Some("AB-1"));
    }
}

mod normalise_template_body_ {
    use super::*;

    #[test]
    fn converts_crlf_and_cr_to_lf_and_ends_with_one_newline() {
        assert_eq!(normalise_template_body("a\r\nb\rc"), "a\nb\nc\n");
        assert_eq!(normalise_template_body("a\n\n\n"), "a\n");
    }

    #[test]
    fn keeps_empty_text_empty_and_drops_nul() {
        assert_eq!(normalise_template_body(""), "");
        assert_eq!(normalise_template_body("\n\r\n"), "");
        assert_eq!(normalise_template_body("a\u{0}b"), "ab\n");
    }

    #[test]
    fn preserves_inner_blank_lines_and_unicode() {
        assert_eq!(
            normalise_template_body("日本語\n\nbody \u{1F600}"),
            "日本語\n\nbody \u{1F600}\n"
        );
    }

    proptest! {
        #[test]
        fn is_idempotent(s in any::<String>()) {
            let once = normalise_template_body(&s);
            prop_assert_eq!(normalise_template_body(&once), once.clone());
            prop_assert!(!once.contains('\r'));
        }
    }
}

mod render_commit_template_ {
    use super::*;

    #[test]
    fn expands_branch_ticket_and_date() {
        assert_eq!(
            render_commit_template(
                "{ticket}: \n\nBranch: {branch}\nDate: {date}",
                &ctx(Some("feature/PROJ-7-x"), None, Some("2026-03-05")),
            ),
            "PROJ-7: \n\nBranch: feature/PROJ-7-x\nDate: 2026-03-05\n"
        );
    }

    #[test]
    fn an_explicit_ticket_wins_missing_values_become_empty() {
        assert_eq!(
            render_commit_template("[{ticket}]", &ctx(Some("PROJ-1"), Some("X-9"), None)),
            "[X-9]\n"
        );
        assert_eq!(
            render_commit_template(
                "[{ticket}] {branch}{date}",
                &CommitTemplateContext::default()
            ),
            "[] \n"
        );
    }

    #[test]
    fn leaves_unknown_placeholders_alone_and_does_not_expand_values_again() {
        assert_eq!(
            render_commit_template("{other} {branch}", &branch("{ticket}")),
            "{other} {ticket}\n"
        );
        assert_eq!(
            render_commit_template("{{branch}} {", &branch("b")),
            "{b} {\n"
        );
    }

    #[test]
    fn normalises_line_endings_of_the_template() {
        assert_eq!(
            render_commit_template("a\r\n{branch}\r\n", &branch("b")),
            "a\nb\n"
        );
    }

    proptest! {
        #[test]
        fn never_throws_and_never_leaves_a_cr(body in any::<String>(), b in any::<String>()) {
            let r = render_commit_template(&body, &branch(&b));
            prop_assert!(!r.contains('\r'));
        }
    }
}

struct Made {
    h: SettingsHarness,
    templates: CommitTemplates,
}

fn make() -> Made {
    let h = harness();
    run(h.settings.load(&o())).unwrap();
    let templates = CommitTemplates::new(Arc::clone(&h.settings));
    Made { h, templates }
}

fn app() -> SettingsWriteOptions {
    SettingsWriteOptions::default()
}

fn repo(path: &str) -> SettingsWriteOptions {
    SettingsWriteOptions::repo(path)
}

fn tpl(id: &str, name: &str, body: &str) -> CommitTemplate {
    CommitTemplate {
        id: id.into(),
        name: name.into(),
        body: body.into(),
    }
}

impl Made {
    fn save(&self, name: &str, body: &str, scope: &SettingsWriteOptions) -> Result<CommitTemplate> {
        run(self.templates.save(name, body, scope))
    }

    fn names(&self, repo: Option<&str>) -> Vec<String> {
        self.templates
            .list(repo)
            .into_iter()
            .map(|t| t.name)
            .collect()
    }
}

mod commit_templates {
    use super::*;

    #[test]
    fn saves_lists_and_persists_templates() {
        let t = make();
        let a = t.save("Bug fix", "fix({ticket}): ", &app()).unwrap();
        let b = t.save("Feature", "feat: ", &app()).unwrap();
        assert_eq!(a.id, "bug-fix");
        assert_eq!(b.id, "feature");
        assert_eq!(t.names(None), ["Bug fix", "Feature"]);
        let again = harness_on(&t.h.store);
        run(again.settings.load(&o())).unwrap();
        assert_eq!(CommitTemplates::new(again.settings).list(None).len(), 2);
    }

    #[test]
    fn saving_the_same_name_replaces_the_body_and_keeps_the_id() {
        let t = make();
        let a = t.save("Fix", "one", &app()).unwrap();
        let b = t.save(" fix ", "two\r\nlines", &app()).unwrap();
        assert_eq!(b.id, a.id);
        assert_eq!(t.templates.list(None), [tpl(&a.id, "fix", "two\nlines")]);
    }

    #[test]
    fn generates_unique_ids_for_names_that_slug_alike_including_unicode_names() {
        let t = make();
        let ids: Vec<String> = ["A b", "A-b", "A  B!", "日本語"]
            .iter()
            .map(|name| t.save(name, "", &app()).unwrap().id)
            .collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 4);
        for id in &ids {
            let mut bytes = id.bytes();
            assert!(
                bytes
                    .next()
                    .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            );
            assert!(bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
        }
    }

    #[test]
    fn rejects_empty_names_oversized_bodies_and_too_many_templates() {
        let t = make();
        assert_eq!(code(t.save("  ", "x", &app())), ErrorCode::InvalidArgument);
        assert_eq!(
            code(t.save("big", &"x".repeat(10_001), &app())),
            ErrorCode::InvalidArgument
        );
        for i in 0..100 {
            t.save(&format!("t{i}"), "", &app()).unwrap();
        }
        assert_eq!(
            code(t.save("overflow", "", &app())),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn default_template_set_render_clear_on_remove() {
        let t = make();
        let a = t.save("Fix", "fix({ticket}): ", &app()).unwrap();
        assert_eq!(t.templates.default_for(None), None);
        assert_eq!(
            t.templates
                .render(None, &CommitTemplateContext::default(), None)
                .unwrap(),
            ""
        );
        run(t.templates.set_default(Some(&a.id), &app())).unwrap();
        assert_eq!(
            t.templates.default_for(None).map(|d| d.id),
            Some(a.id.clone())
        );
        assert_eq!(
            t.templates
                .render(None, &branch("feat/PROJ-1"), None)
                .unwrap(),
            "fix(PROJ-1): \n"
        );
        run(t.templates.remove(&a.id, &app())).unwrap();
        assert!(t.templates.list(None).is_empty());
        assert_eq!(t.templates.default_for(None), None);
        assert_eq!(
            t.h.settings.get(
                setting::COMMIT_DEFAULT_TEMPLATE_ID,
                &SettingsReadOptions::default()
            ),
            None
        );
    }

    #[test]
    fn set_default_validates_the_id_null_clears() {
        let t = make();
        assert_eq!(
            code(run(t.templates.set_default(Some("ghost"), &app()))),
            ErrorCode::InvalidArgument
        );
        let a = t.save("x", "", &app()).unwrap();
        run(t.templates.set_default(Some(&a.id), &app())).unwrap();
        run(t.templates.set_default(None, &app())).unwrap();
        assert_eq!(t.templates.default_for(None), None);
    }

    #[test]
    fn render_by_id_and_unknown_id() {
        let t = make();
        let a = t.save("x", "{branch}", &app()).unwrap();
        assert_eq!(
            t.templates
                .render(Some(&a.id), &branch("main"), None)
                .unwrap(),
            "main\n"
        );
        assert_eq!(
            code(
                t.templates
                    .render(Some("ghost"), &CommitTemplateContext::default(), None)
            ),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn removing_an_unknown_template_is_a_no_op() {
        let t = make();
        let before = t.h.store.writes().len();
        run(t.templates.remove("ghost", &app())).unwrap();
        assert_eq!(t.h.store.writes().len(), before);
    }

    #[test]
    fn repository_templates_are_separate_from_the_app_templates() {
        let t = make();
        t.save("Global", "g", &app()).unwrap();
        let r = t.save("Local", "l", &repo("/work/a")).unwrap();
        assert_eq!(t.names(None), ["Global"]);
        assert_eq!(t.names(Some("/work/a")), ["Global", "Local"]);
        assert_eq!(t.names(Some("/work/b")), ["Global"]);
        assert_eq!(
            t.h.settings
                .get(setting::COMMIT_TEMPLATES, &SettingsReadOptions::default())
                .len(),
            1
        );
        run(t.templates.set_default(Some(&r.id), &repo("/work/a"))).unwrap();
        assert_eq!(
            t.templates.default_for(Some("/work/a")).map(|d| d.name),
            Some("Local".to_owned())
        );
        assert_eq!(t.templates.default_for(None), None);
        assert_eq!(
            t.templates
                .render(None, &CommitTemplateContext::default(), Some("/work/a"))
                .unwrap(),
            "l\n"
        );
        // A global template added later shows up in the repository too.
        let later = t.save("Later", "z", &app()).unwrap();
        assert!(
            t.templates
                .list(Some("/work/a"))
                .iter()
                .any(|x| x.id == later.id)
        );
        run(t.templates.remove(&r.id, &repo("/work/a"))).unwrap();
        assert_eq!(
            t.h.settings.get(
                setting::COMMIT_DEFAULT_TEMPLATE_ID,
                &SettingsReadOptions::repo("/work/a")
            ),
            None
        );
    }

    #[test]
    fn a_repository_template_overrides_a_global_one_with_the_same_id_and_cannot_remove_global_ones()
    {
        let t = make();
        t.save("Fix", "global", &app()).unwrap();
        t.save("Fix", "repo", &repo("/r")).unwrap();
        assert_eq!(t.templates.list(Some("/r")), [tpl("fix", "Fix", "repo")]);
        assert_eq!(t.templates.list(None), [tpl("fix", "Fix", "global")]);
        run(t.templates.remove("fix", &repo("/r"))).unwrap();
        assert_eq!(t.templates.list(Some("/r")), [tpl("fix", "Fix", "global")]);
        run(t.templates.remove("fix", &repo("/r"))).unwrap();
        assert_eq!(t.templates.list(None).len(), 1);
    }

    #[test]
    fn a_default_pointing_at_a_deleted_template_yields_none() {
        let t = make();
        run(t.h.settings.set(
            setting::COMMIT_DEFAULT_TEMPLATE_ID,
            &Some("gone".to_owned()),
            &app(),
        ))
        .unwrap();
        assert_eq!(t.templates.default_for(None), None);
        assert_eq!(
            t.templates
                .render(None, &CommitTemplateContext::default(), None)
                .unwrap(),
            ""
        );
    }
}
