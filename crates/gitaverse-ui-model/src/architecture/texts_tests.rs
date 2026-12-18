//! Every sentence the view model writes for Architecture (ui-spec.md sections 2 to 7, 9 and
//! 15.9), asserted once.

use std::sync::Arc;

use super::*;
use crate::architecture::tests::{ctr, ext, model};
use crate::architecture::{ArchExportPlan, Cut, ExportChoice, ExportFile, demo_model};

fn id(text: &str) -> ElementId {
    ElementId::parse(text).unwrap()
}

#[test]
fn the_whole_view_states_say_what_the_spec_says() {
    assert_eq!(
        NEEDS_A_FOLDER,
        "Open a repository or a folder to see its architecture"
    );
    assert_eq!(
        FIRST_TIME_TEXT,
        "Architecture reads this repository's manifests, deployment files, workflows and schema \
         files and draws what they prove. It runs on this computer; nothing is sent anywhere."
    );
    assert_eq!(READ_BUTTON, "Read the architecture");
    assert_eq!(
        NOTHING_FOUND_TEXT,
        "Nothing recognisable was found here. Gitaverse looked for project manifests (Rust, \
         JavaScript, Python, Go, Java, Kotlin, .NET), Dockerfiles, compose files, Kubernetes, \
         Helm, Terraform, Pulumi and CloudFormation files, GitHub Actions and GitLab CI \
         pipelines, and database schemas."
    );
    assert_eq!(
        failed_text("permission denied"),
        "Could not read this folder: permission denied"
    );
    assert_eq!(TRY_AGAIN, "Try again");
    assert_eq!(STALE_TEXT, "The files changed since this was read.");
    assert_eq!(REFRESH_BUTTON, "Refresh");
    assert_eq!(
        NEWER_TEXT,
        ".gitaverse/architecture.json was written by a newer Gitaverse. It is shown as read from \
         your files, and will not be overwritten."
    );
    assert_eq!(
        INVALID_TEXT,
        ".gitaverse/architecture.json could not be read. Saving will replace it."
    );
    assert_eq!(
        PRIVACY_TEXT,
        "Read from your files on this computer. Nothing is sent."
    );
    assert_eq!(DETAILS_HINT, "Select a part to see what proves it.");
    assert_eq!(TABS_NAME, "Architecture diagrams");
    assert_eq!(REFRESH_TOOLTIP, "Read again");
    assert_eq!(SAVE_TOOLTIP, "Save to repository");
    assert_eq!(SAVED_TEXT, "Saved to .gitaverse/architecture.json");
    assert_eq!(
        toolbar_tooltip(false, false),
        "Show the architecture of this repository (Ctrl+Shift+A)"
    );
    assert_eq!(
        toolbar_tooltip(false, true),
        "Show the architecture of this folder (Ctrl+Shift+A)"
    );
    assert_eq!(
        toolbar_tooltip(true, false),
        "Back to the history (Ctrl+Shift+A)"
    );
    assert_eq!(
        toolbar_tooltip(true, true),
        "Back to the folder (Ctrl+Shift+A)"
    );
}

#[test]
fn the_phases_and_the_ready_line() {
    assert_eq!(phase_text(ArchPhase::Listing, 0), "Listing files…");
    assert_eq!(phase_text(ArchPhase::Reading, 212), "Reading 212 files…");
    assert_eq!(phase_text(ArchPhase::Reading, 1), "Reading 1 file…");
    assert_eq!(
        phase_text(ArchPhase::Assembling, 212),
        "Putting it together…"
    );
    let m = model(|m| {
        m.containers = vec![
            ctr("api", ContainerKind::Api),
            ctr("worker", ContainerKind::Worker),
            ctr("db", ContainerKind::Database),
            ctr("redis", ContainerKind::Cache),
        ];
        m.externals = vec![
            ext("stripe", "Stripe", ExternalCategory::Payments),
            ext("sendgrid", "SendGrid", ExternalCategory::Email),
            ext("aws-s3", "Amazon S3", ExternalCategory::ObjectStorage),
        ];
    });
    assert_eq!(
        ready_text(&m),
        "Architecture ready: 2 services, 2 data stores, 3 external systems"
    );
    assert_eq!(
        ready_text(&model(|_| {})),
        "Architecture ready: nothing recognisable was found."
    );
    assert!(nothing_found(&model(|_| {})));
    assert!(!nothing_found(&m));
}

#[test]
fn the_cuts_line_groups_its_numbers() {
    let mut m = model(|_| {});
    assert_eq!(cuts_text(&m), None);
    m.coverage.cuts = vec![Cut {
        limit: Arc::from("files listed"),
        detail: Arc::from("5000 files is the limit (1240 files were left out)"),
    }];
    assert_eq!(
        cuts_text(&m).as_deref(),
        Some("Not everything was read: 5,000 files is the limit (1,240 files were left out).")
    );
    assert_eq!(grouped(1_804), "1,804");
    assert_eq!(grouped(12), "12");
    assert_eq!(grouped(1_000_000), "1,000,000");
}

#[test]
fn the_save_button_and_the_canvas_name() {
    let label = |s| {
        let l = save_label(s);
        (l.text, l.dot, l.enabled)
    };
    assert_eq!(label(SavedState::Missing), ("Save", true, true));
    assert_eq!(label(SavedState::Differs), ("Save", true, true));
    assert_eq!(label(SavedState::Same), ("Saved", false, false));
    assert_eq!(label(SavedState::Newer), ("Save", false, false));
    assert_eq!(
        canvas_name(Diagram::Containers, 9, 12),
        "Containers diagram: 9 parts, 12 links"
    );
    assert_eq!(
        canvas_name(Diagram::Pipelines, 1, 1),
        "CI/CD diagram: 1 part, 1 link"
    );
    assert_eq!(drawn_in_text(Diagram::Data), "Drawn in Data");
}

#[test]
fn the_export_dialog_says_what_each_file_gets() {
    let file = |change, lines, region_lines| ExportFile {
        path: "README.md".to_owned(),
        exists: true,
        change,
        lines,
        region_lines,
    };
    assert_eq!(
        export_file_text(&file(ExportChange::NewFile, 214, 214)),
        "new file · 214 lines"
    );
    assert_eq!(
        export_file_text(&file(ExportChange::RegionAdded, 400, 214)),
        "214 lines added at the end, between the Gitaverse markers"
    );
    assert_eq!(
        export_file_text(&file(ExportChange::RegionReplaced, 400, 214)),
        "the part between the Gitaverse markers is replaced (214 lines)"
    );
    assert_eq!(
        export_file_text(&file(ExportChange::LinkAdded, 341, 1)),
        "1 line added between the Gitaverse markers"
    );
    assert_eq!(
        export_file_text(&file(ExportChange::LinkReplaced, 341, 1)),
        "the link line between the Gitaverse markers is replaced"
    );
    assert_eq!(
        export_file_text(&file(ExportChange::Unchanged, 341, 1)),
        "no change"
    );
    assert_eq!(
        export_no_markers_text(&file(ExportChange::RegionAdded, 400, 214)).as_deref(),
        Some("README.md has no Gitaverse section yet: it will be added at the end.")
    );
    assert_eq!(
        export_no_markers_text(&file(ExportChange::RegionReplaced, 400, 214)),
        None
    );
    assert_eq!(EXPORT_TITLE, "Export architecture diagrams");
    assert_eq!(
        EXPORT_COLOURS_TEXT,
        "The diagrams are written in colour, with a legend. GitHub draws them as you see here."
    );
    assert_eq!(EXPORT_PREPARING, "Preparing…");
    assert_eq!(
        EXPORT_NOTHING_TEXT,
        "These files already hold exactly this. Nothing to write."
    );
    assert_eq!(
        EXPORT_MARKERS_TEXT,
        "Only the part between the Gitaverse markers is written. Your own text stays as it is."
    );
    assert_eq!(
        EXPORT_NO_README_TEXT,
        "This repository has no README.md, so no link is added."
    );
    assert_eq!(
        export_choice_label(&ExportChoice::Docs),
        "docs/architecture.md, linked from README.md"
    );
    assert_eq!(
        export_choice_label(&ExportChoice::Readme),
        "README.md, as a section"
    );
    assert_eq!(
        export_choice_label(&ExportChoice::Other("x.md".to_owned())),
        "Another file…"
    );
    let plan = ArchExportPlan {
        files: Vec::new(),
        preview: Arc::from(""),
        recommended: ExportChoice::Docs,
        readme_lines: Some(340),
    };
    assert_eq!(
        export_recommended_text(&plan).as_deref(),
        Some("recommended: README.md has 340 lines")
    );
    assert_eq!(
        exported_text(&["docs/architecture.md".to_owned(), "README.md".to_owned()]),
        "Exported docs/architecture.md and README.md"
    );
    assert_eq!(
        exported_text(&["docs/architecture.md".to_owned()]),
        "Exported docs/architecture.md"
    );
    // The colours row: the kinds of the shown model, in the palette's order.
    let m = model(|m| {
        m.containers = vec![
            ctr("db", ContainerKind::Database),
            ctr("api", ContainerKind::Api),
        ];
        m.externals = vec![ext("stripe", "Stripe", ExternalCategory::Payments)];
    });
    assert_eq!(
        export_kinds(&m),
        [Tone::Service, Tone::Database, Tone::External]
    );
}

#[test]
fn accessible_names_follow_the_table_of_section_15_9() {
    let m = demo_model();
    let name = |text: &str| part_name(&m, &id(text)).text();
    assert_eq!(name("ctr:services/api#api"), "api, service");
    assert_eq!(name("act:user"), "Customer, actor, a guess");
    assert_eq!(name("ext:aws-s3"), "Amazon S3, object storage, external");
    assert_eq!(name("ext:stripe"), "Stripe, external system");
    assert_eq!(name("ctr:docker-compose.yml#redis"), "Redis, cache");
    assert_eq!(
        name("ctr:services/worker#worker"),
        "worker, worker, approximate"
    );
    assert_eq!(name("cmp:packages/db"), "db, component, layer Shared");
    assert_eq!(name("cmp:tools/test-utils"), "test-utils, component");
    assert_eq!(name("ent:services/api/prisma#order"), "Order, entity");
    assert_eq!(name("env:staging"), "staging, environment");
    assert_eq!(name("sys:system"), "shop, system");
    // A job has a word of its own, not its tone's ("pipeline").
    let job = ElementId::job(".github/workflows/deploy.yml", "build-image");
    assert_eq!(kind_word(&m, &job, super::super::tone_of(&m, &job)), "job");
    assert!(part_name(&m, &job).text().starts_with("build-image, job"));
    // Wave 4 inserts the status and age sentences before the confidence word.
    let mut n = part_name(&m, &id("ctr:services/worker#worker"));
    n.status = Some("new since 7 days ago".to_owned());
    n.age = Some("added 3 days ago".to_owned());
    assert_eq!(
        n.text(),
        "worker, worker, new since 7 days ago, added 3 days ago, approximate"
    );
    assert_eq!(
        part_description("Worker · BullMQ, Node.js", Some("services/worker")),
        "Worker · BullMQ, Node.js, services/worker"
    );
    assert_eq!(part_description("Actor · person", None), "Actor · person");
    assert_eq!(
        part_tooltip("Customer", "Actor · person", None),
        "Customer\nActor · person"
    );
    assert_eq!(
        relation_name("api", RelationKind::Publishes, "redis", "queue emails"),
        "api publishes to redis, queue emails"
    );
    assert_eq!(
        relation_name(
            "Stripe",
            RelationKind::Webhook,
            "api",
            "webhook POST /hooks"
        ),
        "Stripe sends webhooks to api, webhook POST /hooks"
    );
    assert_eq!(
        relation_name("a", RelationKind::DependsOn, "b", "depends on"),
        "a depends on b"
    );
    assert_eq!(
        relation_text(RelationKind::Consumes, "queue \"emails\""),
        "consumes · queue \"emails\""
    );
    assert_eq!(relation_text(RelationKind::Deploys, ""), "deploys");
}

#[test]
fn kind_lines_confidence_words_and_counts() {
    let m = demo_model();
    let line = |text: &str| element_kind_line(&m, &id(text));
    assert_eq!(
        line("ctr:services/worker#worker"),
        "Worker · BullMQ, Node.js"
    );
    assert_eq!(line("ext:stripe"), "External · Payments");
    assert_eq!(line("act:developer"), "Actor · developer");
    assert_eq!(line("cmp:packages/db"), "Shared · Package");
    assert_eq!(line("ent:services/api/prisma#user"), "Entity · Prisma");
    assert_eq!(line("ctr:docker-compose.yml#db"), "Database · postgres:16");
    assert_eq!(
        line("pipe:.github/workflows/ci.yml"),
        "CI pipeline · GitHub Actions"
    );
    assert_eq!(
        line("job:.github/workflows/deploy.yml#build-image"),
        "Build job · ghcr.io/shop/api, ghcr.io/shop/worker"
    );
    assert_eq!(line("env:production"), "Environment · production");
    assert_eq!(confidence_word(Confidence::Exact), None);
    assert_eq!(confidence_word(Confidence::Heuristic), Some("approximate"));
    assert_eq!(confidence_word(Confidence::Guess), Some("a guess"));
    assert_eq!(confidence_chip(Confidence::Heuristic), Some("≈ approx."));
    assert_eq!(confidence_chip(Confidence::Guess), Some("guess"));
    assert_eq!(evidence_confidence(Confidence::Heuristic), "heuristic");
    assert_eq!(count(1, "part", "parts"), "1 part");
    assert_eq!(count(2_000, "part", "parts"), "2,000 parts");
    assert_eq!(and_list(&[]), "");
    assert_eq!(
        and_list(&["a".to_owned(), "b".to_owned(), "c".to_owned()]),
        "a, b and c"
    );
}

#[test]
fn a_frontend_a_worker_a_database_and_object_storage_wear_the_mocks_glyphs() {
    for (tone, icon) in [
        (Tone::Frontend, "kind_frontend"),
        (Tone::Worker, "kind_worker"),
        (Tone::Database, "kind_database"),
        (Tone::Storage, "kind_storage"),
    ] {
        assert_eq!(tone_icon(None, tone), icon, "{tone:?}");
        assert_eq!(
            tone_icon(Some(ElementKind::Container), tone),
            icon,
            "{tone:?}"
        );
        assert!(ICONS.contains(&icon));
    }
    // A component, an entity and an environment keep their own.
    assert_eq!(
        tone_icon(Some(ElementKind::Entity), Tone::Database),
        "description"
    );
}

#[test]
fn the_button_at_the_end_of_details_goes_back_to_the_changes_or_clears_the_selection() {
    let mut v = crate::architecture::tests::view_of(model(|m| {
        m.containers = vec![ctr("api", ContainerKind::Api)];
    }));
    assert_eq!(details_back_label(&v), "Clear the selection");
    assert_eq!(details_back_label(&v), CLEAR_SELECTION_LABEL);
    let base = model(|_| {});
    let (d, _) = crate::architecture::compare(
        &base,
        &std::collections::BTreeMap::new(),
        v.model.as_deref().unwrap(),
    );
    v.diff = Some(Arc::new(d));
    assert_eq!(details_back_label(&v), "Back to the changes");
    assert_eq!(details_back_label(&v), BACK_TO_CHANGES_LABEL);
}

#[test]
fn the_canvas_hint_says_how_to_move_around() {
    assert_eq!(
        CANVAS_HINT,
        "Drag to pan · Ctrl + wheel or pinch to zoom · arrow keys move between parts"
    );
}
