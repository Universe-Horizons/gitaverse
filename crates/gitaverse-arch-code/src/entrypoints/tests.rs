use super::*;
use crate::externals::imports;
use crate::source::prepare;
use gitaverse_arch_model::{FileRole, SourceFile};

fn files(list: &[(&str, &str)]) -> Vec<SourceFile> {
    list.iter()
        .map(|(p, t)| SourceFile {
            path: Arc::from(*p),
            role: FileRole::Source,
            text: Arc::from(*t),
        })
        .collect()
}

fn run(list: &[(&str, &str)]) -> (Vec<EntrypointFact>, Vec<UseFact>) {
    let files = files(list);
    let sources = prepare(&files);
    let cat = crate::catalogue::catalogue();
    let m = mounts(&sources);
    let (mut eps, mut uses) = (Vec::new(), Vec::new());
    for src in &sources {
        let imports = imports(src);
        routes(src, &imports, cat, &m, &mut eps);
        queues(src, &imports, cat, &mut eps, &mut uses);
    }
    (eps, uses)
}

#[test]
fn routers_are_recognised_by_their_names() {
    for name in [
        "app",
        "router",
        "server",
        "fastify",
        "api",
        "ordersRouter",
        "adminRoutes",
        "mainApp",
    ] {
        assert!(is_router(name), "{name}");
    }
    for name in ["axios", "http", "client", "Router", "map", "cache"] {
        assert!(!is_router(name), "{name}");
    }
}

#[test]
fn paths_join_with_their_mount_prefix() {
    assert_eq!(join("/webhooks", "/stripe"), "/webhooks/stripe");
    assert_eq!(join("/orders", "/"), "/orders");
    assert_eq!(join("", "/"), "/");
    assert_eq!(join("", "/x"), "/x");
}

#[test]
fn a_router_mounted_twice_keeps_its_own_paths() {
    let (eps, _) = run(&[
        (
            "src/a.ts",
            "app.use('/v1', r1Router);\napp.use('/v2', r1Router);\n",
        ),
        ("src/b.ts", "r1Router.get('/items', h);\n"),
    ]);
    assert_eq!(eps.len(), 1);
    assert_eq!(eps[0].path.as_ref(), "/items");
}

#[test]
fn webhooks_take_their_vendor_from_a_segment_or_the_one_import() {
    let (eps, _) = run(&[(
        "src/hooks.ts",
        "import Stripe from 'stripe';\nimport { Pool } from 'pg';\napp.post('/webhooks/in', h);\napp.post('/hooks/slack/webhook', h);\napp.all('/status', h);\n",
    )]);
    let found: Vec<(EntrypointKind, Option<&str>, &str, Option<&str>)> = eps
        .iter()
        .map(|e| {
            (
                e.kind,
                e.method.as_deref(),
                e.path.as_ref(),
                e.vendor.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                EntrypointKind::Webhook,
                Some("POST"),
                "/webhooks/in",
                Some("stripe")
            ),
            (
                EntrypointKind::Webhook,
                Some("POST"),
                "/hooks/slack/webhook",
                Some("slack-api")
            ),
            (EntrypointKind::Http, None, "/status", None),
        ]
    );
}

#[test]
fn queues_need_bullmq_or_bull() {
    let (eps, uses) = run(&[
        (
            "src/w.ts",
            "import { Worker, Queue } from 'bullmq';\nnew Worker('mail', fn);\nnew Queue(\"mail\");\n",
        ),
        ("src/web.ts", "const w = new Worker('thumbs.js');\n"),
    ]);
    assert_eq!(eps.len(), 1);
    assert_eq!(eps[0].kind, EntrypointKind::QueueConsumer);
    assert_eq!(eps[0].path.as_ref(), "mail");
    let rel: Vec<(RelationKind, &str)> = uses
        .iter()
        .map(|u| (u.relation, u.label.as_ref()))
        .collect();
    assert_eq!(
        rel,
        [
            (RelationKind::Consumes, "queue \"mail\""),
            (RelationKind::Publishes, "queue \"mail\""),
        ]
    );
    assert!(uses.iter().all(|u| u.product.as_deref() == Some("redis")));
}
