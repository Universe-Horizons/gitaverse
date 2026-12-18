use gitaverse_arch_model::TreeEntry;

use super::*;

#[test]
fn an_overlay_folder_or_an_environment_namespace_is_the_variant() {
    assert_eq!(
        variant("k8s/overlays/staging/patch.yaml", None).as_deref(),
        Some("staging")
    );
    assert_eq!(
        variant("k8s/overlays/prod/x/patch.yaml", Some("shop")).as_deref(),
        Some("prod")
    );
    assert_eq!(
        variant("k8s/api.yaml", Some("production")).as_deref(),
        Some("production")
    );
    assert_eq!(variant("k8s/api.yaml", Some("shop")), None);
    assert_eq!(variant("k8s/overlays/x.yaml", None), None);
}

#[test]
fn an_overlay_replaces_an_images_name_and_tag() {
    assert_eq!(
        split_image("ghcr.io/shop/api:1.2"),
        ("ghcr.io/shop/api", Some("1.2"))
    );
    assert_eq!(
        split_image("localhost:5000/api"),
        ("localhost:5000/api", None)
    );
    assert_eq!(split_image("api@sha256:abc"), ("api", None));
    let k = yaml::parse(
        "images:\n  - name: ghcr.io/shop/api\n    newTag: \"2.0\"\n  - name: web\n    newName: ghcr.io/shop/web\n",
    )
    .unwrap()
    .remove(0);
    assert_eq!(
        &*new_image(&k, "ghcr.io/shop/api:1.2"),
        "ghcr.io/shop/api:2.0"
    );
    assert_eq!(&*new_image(&k, "web:3"), "ghcr.io/shop/web:3");
    assert_eq!(&*new_image(&k, "worker:1"), "worker:1");
}

#[test]
fn a_file_is_a_manifest_by_a_line_that_starts_with_api_version() {
    assert!(meant_as_manifest("# x\napiVersion: v1\nkind: [\n"));
    assert!(!meant_as_manifest("  apiVersion: v1\n"));
    assert!(!meant_as_manifest("name: x\n"));
}

#[test]
fn the_files_under_a_charts_templates_folder_are_helm_templates() {
    let tree: Vec<TreeEntry> = ["deploy/web/Chart.yaml", "Chart.yaml"]
        .iter()
        .map(|p| TreeEntry {
            path: Arc::from(*p),
            size: None,
        })
        .collect();
    let input = Input::new(&tree, &[]);
    assert!(helm_template(
        &input,
        "deploy/web/templates/deployment.yaml"
    ));
    assert!(helm_template(&input, "deploy/web/templates/sub/svc.yaml"));
    assert!(helm_template(&input, "templates/a.yaml"));
    assert!(!helm_template(&input, "deploy/templates/deployment.yaml"));
    assert!(!helm_template(&input, "deploy/web/deployment.yaml"));
}

#[test]
fn a_secret_or_config_map_is_where_variables_come_from_never_a_variable_name() {
    let doc = yaml::parse(
        "apiVersion: apps/v1\n\
         kind: Deployment\n\
         metadata:\n  name: api\n\
         spec:\n  template:\n    spec:\n      containers:\n\
         \x20       - name: api\n\
         \x20         image: api:1\n\
         \x20         env:\n\
         \x20           - name: DATABASE_URL\n\
         \x20             value: placeholder-value\n\
         \x20           - name: DB_PASSWORD\n\
         \x20             valueFrom:\n\
         \x20               secretKeyRef:\n\
         \x20                 name: db-credentials\n\
         \x20                 key: password\n\
         \x20           - name: LOG_LEVEL\n\
         \x20             valueFrom:\n\
         \x20               configMapKeyRef:\n\
         \x20                 name: settings\n\
         \x20                 key: level\n\
         \x20         envFrom:\n\
         \x20           - secretRef:\n\
         \x20               name: api-secrets\n\
         \x20           - configMapRef:\n\
         \x20               name: api-config\n",
    )
    .unwrap()
    .remove(0);
    let w = workload("k8s/api.yaml", "Deployment", "api", None, &doc);
    let names: Vec<&str> = w.fact.env_names.iter().map(AsRef::as_ref).collect();
    assert_eq!(names, ["DATABASE_URL", "DB_PASSWORD", "LOG_LEVEL"]);
    let note = sources_note(&w).expect("a note on where the variables come from");
    assert_eq!(
        &*note.text,
        "api also takes variables from Secret api-secrets and ConfigMap api-config; their names \
         are not in k8s/api.yaml."
    );
    assert_eq!(note.kind, NoteKind::Coverage);
    let evidence = note.evidence.first().unwrap();
    assert_eq!(&*evidence.matched, "Deployment api envFrom");
    assert!(!note.text.contains("placeholder-value"));
    // Without `envFrom`, no note.
    let plain = yaml::parse(
        "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web\nspec:\n  template:\n    spec:\n      containers:\n        - name: web\n          image: web:1\n",
    )
    .unwrap()
    .remove(0);
    assert!(sources_note(&workload("k8s/web.yaml", "Deployment", "web", None, &plain)).is_none());
}
