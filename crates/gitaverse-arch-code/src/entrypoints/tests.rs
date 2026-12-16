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

fn path_and_matched(eps: &[EntrypointFact]) -> Vec<(&str, &str, u32)> {
    eps.iter()
        .map(|e| {
            (
                e.path.as_ref(),
                e.evidence.matched.as_ref(),
                e.evidence.lines.map_or(0, |l| l.start),
            )
        })
        .collect()
}

#[test]
fn a_mounted_route_cites_its_line_and_where_the_prefix_comes_from() {
    let (eps, _) = run(&[
        (
            "services/api/src/server.ts",
            "const app = express();\n\napp.use('/webhooks', express.raw({ type: 'application/json' }), webhooksRouter);\napp.use('/', rootRouter);\n",
        ),
        (
            "services/api/src/routes/webhooks.ts",
            "export const webhooksRouter = Router();\nwebhooksRouter.post('/stripe', h);\nwebhooksRouter.get('/', h);\n",
        ),
        (
            "services/api/src/routes/root.ts",
            "rootRouter.get('/health', h);\n",
        ),
    ]);
    assert_eq!(
        path_and_matched(&eps),
        [
            (
                "/health",
                "GET /health, mounted at / (services/api/src/server.ts:4)",
                1
            ),
            (
                "/webhooks/stripe",
                "POST /stripe, mounted at /webhooks (services/api/src/server.ts:3)",
                2
            ),
            (
                "/webhooks",
                "GET /, mounted at /webhooks (services/api/src/server.ts:3)",
                3
            ),
        ]
    );
}

#[test]
fn a_route_that_is_not_mounted_keeps_its_matched_text() {
    let (eps, _) = run(&[(
        "src/server.ts",
        "app.post('/orders', h);\nordersRouter.del('/orders/:id', h);\n",
    )]);
    assert_eq!(
        path_and_matched(&eps),
        [
            ("/orders", "POST /orders", 1),
            ("/orders/:id", "DELETE /orders/:id", 2)
        ]
    );
}

#[test]
fn a_router_mounted_under_two_prefixes_gets_no_prefix_and_no_mount() {
    let (eps, _) = run(&[
        (
            "src/a.ts",
            "app.use('/v1', r1Router);\napp.use('/v2', r1Router);\n",
        ),
        ("src/b.ts", "r1Router.post('/items', h);\n"),
    ]);
    assert_eq!(path_and_matched(&eps), [("/items", "POST /items", 1)]);
}

#[test]
fn a_long_mounted_route_leaves_out_the_place_then_shortens_its_path() {
    let at = Mount {
        path: format!("services/{}/src/server.ts", "a".repeat(60)),
        line: 12,
    };
    // Short enough with the place.
    let placed = mounted_matched("POST", "/stripe", "/webhooks", &at);
    assert!(placed.ends_with(":12)"), "{placed}");
    // Too long with the place, short enough without it.
    let own = format!("/{}", "b".repeat(100));
    let unplaced = mounted_matched("POST", &own, "/webhooks", &at);
    assert_eq!(unplaced, format!("POST {own}, mounted at /webhooks"));
    // Too long without the place: the path is shortened.
    let own = format!("/{}", "c".repeat(300));
    let short = mounted_matched("POST", &own, "/webhooks", &at);
    assert_eq!(short.chars().count(), MAX_MATCHED_CHARS);
    assert!(short.starts_with("POST /ccc"), "{short}");
    assert!(short.ends_with("…, mounted at /webhooks"), "{short}");
    // A prefix too long for any path: the text is cut at the limit.
    let prefix = format!("/{}", "d".repeat(300));
    let cut = mounted_matched("GET", "/x", &prefix, &at);
    assert_eq!(cut.chars().count(), MAX_MATCHED_CHARS);

    // Through the detector: the route's path stays whole, its evidence fits a model.
    let route = format!("webhooksRouter.post('{own}', h);\n");
    let (eps, _) = run(&[
        ("src/server.ts", "app.use('/webhooks', webhooksRouter);\n"),
        ("src/hooks.ts", &route),
    ]);
    assert_eq!(eps.len(), 1);
    assert_eq!(eps[0].path.as_ref(), format!("/webhooks{own}"));
    assert_eq!(eps[0].evidence.matched.as_ref(), short);
}

fn shown(eps: &[EntrypointFact]) -> Vec<String> {
    let mut out: Vec<String> = eps
        .iter()
        .map(|e| {
            format!(
                "{:?} {} {}{}",
                e.kind,
                e.method.as_deref().unwrap_or("ALL"),
                e.path,
                e.vendor
                    .as_deref()
                    .map(|v| format!(" ({v})"))
                    .unwrap_or_default()
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn flask_and_fastapi_decorators_are_routes() {
    let py = "from fastapi import APIRouter\nimport stripe\nrouter = APIRouter(prefix=\"/orders/\")\napi_v2 = FastAPI()\n\n@router.get(\"/{id}\")\ndef one(id): ...\n\n@router.delete(\"\")\ndef gone(): ...\n\n@app.route(\"/legacy\", methods=[\"PUT\", 'patch'])\ndef legacy(): ...\n\n@app.route(\"/plain\")\ndef plain(): ...\n\n@api_v2.post(\"/webhooks/payments\")\ndef hook(): ...\n\n@cache.get(\"/not-a-route\")\ndef cached(): ...\n";
    let (eps, _) = run(&[("app/main.py", py)]);
    assert_eq!(
        shown(&eps),
        [
            "Http DELETE /orders",
            "Http GET /orders/{id}",
            "Http GET /plain",
            "Http PATCH /legacy",
            "Http PUT /legacy",
            "Webhook POST /webhooks/payments (stripe)",
        ]
    );
}

#[test]
fn django_patterns_are_routes_only_in_urls_files() {
    let urls = "urlpatterns = [\n    path(\"orders/<int:pk>/\", v.detail),\n    re_path(r\"^hooks/webhook/github/$\", v.hook),\n    path(\"api/\", include(\"api.urls\")),\n]\n";
    let (eps, _) = run(&[("shop/urls.py", urls), ("shop/views.py", urls)]);
    assert_eq!(
        shown(&eps),
        [
            "Http ALL /orders/<int:pk>/",
            "Webhook ALL /hooks/webhook/github/ (github-api)",
        ]
    );
}

#[test]
fn celery_tasks_are_queue_consumers() {
    let py = "@app.task\ndef a(): ...\n\n@celery.task(name=\"billing.charge\", retry=3)\nasync def b(): ...\n\n@shared_task(bind=True)\ndef c(self): ...\n\n# @shared_task\ndef d(): ...\n";
    let (eps, uses) = run(&[("app/tasks.py", py)]);
    assert_eq!(uses, []);
    assert_eq!(
        shown(&eps),
        [
            "QueueConsumer ALL a",
            "QueueConsumer ALL billing.charge",
            "QueueConsumer ALL c",
        ]
    );
}

#[test]
fn go_handlers_and_router_groups_are_routes() {
    let go = "func main() {\n\thttp.HandleFunc(\"/health\", h)\n\thttp.Handle(\"POST /items/{id}\", h)\n\tresp, _ := http.Get(\"/relative\")\n\tapi := e.Group(\"/api\")\n\tv2 := api.Group(\"/v2/\")\n\tv2.PUT(\"/orders/:id\", h)\n\tr.Get(\"/chi\", h)\n\tapp.All(\"/any\", h)\n\thttpClient.Get(\"/x\")\n}\n";
    let (eps, _) = run(&[("main.go", go)]);
    assert_eq!(
        shown(&eps),
        [
            "Http ALL /any",
            "Http ALL /health",
            "Http GET /chi",
            "Http POST /items/{id}",
            "Http PUT /api/v2/orders/:id",
        ]
    );
}

#[test]
fn spring_mappings_take_the_class_prefix() {
    let java = "@RestController\n@RequestMapping(path = \"/api/orders/\")\npublic class OrderController {\n  @GetMapping\n  public List<Order> all() {}\n  @PostMapping({\"/a\", \"/b\"})\n  public void two() {}\n  @RequestMapping(value = \"/x\", method = {RequestMethod.GET, RequestMethod.HEAD})\n  public void x() {}\n  @DeleteMapping(\"/{id}\")\n  public void del() {}\n}\n@RestController\nclass Plain {\n  @GetMapping(\"/plain\")\n  void p() {}\n}\n";
    let (eps, _) = run(&[("src/OrderController.java", java)]);
    assert_eq!(
        shown(&eps),
        [
            "Http DELETE /api/orders/{id}",
            "Http GET /api/orders",
            "Http GET /api/orders/x",
            "Http GET /plain",
            "Http HEAD /api/orders/x",
            "Http POST /api/orders/a",
            "Http POST /api/orders/b",
        ]
    );
}

#[test]
fn aspnet_attributes_and_minimal_apis_are_routes() {
    let controller = "[ApiController]\n[Route(\"api/[controller]\")]\npublic sealed class PaymentsController : ControllerBase\n{\n    [HttpGet(\"{id}\")]\n    public IActionResult One(int id) => Ok();\n    [HttpPost, Route(\"webhook/stripe\")]\n    public IActionResult Hook() => Ok();\n    [HttpDelete(\"/absolute/{id}\")]\n    public IActionResult Gone(int id) => Ok();\n    [Route(\"any\")]\n    public IActionResult Any() => Ok();\n}\n";
    let program = "var app = WebApplication.Create();\nvar api = app.MapGroup(\"/api\");\nvar v1 = api.MapGroup(\"v1\");\nv1.MapPut(\"items/{id}\", h);\napp.MapDelete(\"/x\", h);\n// app.MapGet(\"/commented\", h);\n";
    let (eps, _) = run(&[
        ("Controllers/PaymentsController.cs", controller),
        ("Program.cs", program),
    ]);
    assert_eq!(
        shown(&eps),
        [
            "Http ALL /api/Payments/any",
            "Http DELETE /absolute/{id}",
            "Http DELETE /x",
            "Http GET /api/Payments/{id}",
            "Http PUT /api/v1/items/{id}",
            "Webhook POST /api/Payments/webhook/stripe (stripe)",
        ]
    );
}

#[test]
fn a_call_left_open_is_read_only_to_the_bound() {
    let far = format!("({})", "a".repeat(MAX_CALL_BYTES + 10));
    assert_eq!(matching_paren(far.as_bytes(), 0), None);
    assert_eq!(call_end(far.as_bytes(), 0), MAX_CALL_BYTES);
    assert_eq!(matching_paren(b"(a(b)c)", 0), Some(6));
    assert_eq!(call_end(b"(a(b", 0), 4);
}

#[test]
fn many_annotations_left_open_are_read_in_time() {
    // Each annotation opens a call no `)` closes: before the bound, each one was read to the end
    // of the file (over a minute for this file); its routes are still found.
    let text = format!(
        "@RestController\nclass A {{\n{}}}\n",
        "@GetMapping({\"/x\",\n".repeat(12_000)
    );
    let (eps, _) = run(&[("src/main/java/A.java", text.as_str())]);
    let shown = shown(&eps);
    assert_eq!(shown.len(), 12_000);
    assert!(
        shown.iter().all(|s| s == "Http GET /x"),
        "{:?}",
        shown.first()
    );
}

#[test]
fn an_array_of_paths_left_open_ends_at_its_last_path() {
    // The `{` of the array and the `(` of the call are never closed: the strings after the array
    // are code, not paths (before, each one became a route, and a file of such annotations took
    // every string to the bound for each one).
    let java = "@RestController\nclass A {\n  @GetMapping({\"/a\", \"/b\",\n  void x() { log(\"not a path\"); }\n  @PostMapping(\"/c\")\n  void y() {}\n}\n";
    let (eps, _) = run(&[("src/A.java", java)]);
    assert_eq!(shown(&eps), ["Http GET /a", "Http GET /b", "Http POST /c"]);
}
