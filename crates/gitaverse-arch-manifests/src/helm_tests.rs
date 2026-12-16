use super::*;

fn node(text: &str) -> Arc<Node> {
    yaml::parse(text).unwrap().remove(0)
}

#[test]
fn a_values_files_name_gives_its_environment() {
    assert_eq!(variant("values.yaml"), None);
    assert_eq!(
        variant("values-production.yaml").as_deref(),
        Some("production")
    );
    assert_eq!(variant("values.staging.yaml").as_deref(), Some("staging"));
    assert_eq!(variant("values-.yaml"), None);
}

#[test]
fn a_data_store_dependency_is_a_service_with_an_image_the_catalogue_can_know() {
    let bitnami = node(
        "name: postgresql\nversion: 15.x\nrepository: https://charts.bitnami.com/bitnami\nalias: db\n",
    );
    let fact = store("Chart.yaml", &bitnami).unwrap();
    assert_eq!(&*fact.name, "db");
    assert_eq!(fact.image.as_deref(), Some("bitnami/postgresql"));
    assert_eq!(&*fact.definition, "helm");
    let oci = node("name: redis\nrepository: oci://registry-1.docker.io/bitnamicharts\n");
    assert_eq!(
        store("Chart.yaml", &oci).unwrap().image.as_deref(),
        Some("bitnami/redis")
    );
    let other = node("name: kafka\nrepository: https://charts.example.com\n");
    let fact = store("Chart.yaml", &other).unwrap();
    assert_eq!(
        (&*fact.name, fact.image.as_deref()),
        ("kafka", Some("kafka"))
    );
    let common = node("name: common\nrepository: https://charts.bitnami.com/bitnami\n");
    assert_eq!(store("Chart.yaml", &common), None);
}

#[test]
fn values_give_the_image_repository_and_replicas() {
    let values = node("replicaCount: 3\nimage:\n  repository: ghcr.io/shop/api\n  tag: \"1.0\"\n");
    assert_eq!(image(&values).as_deref(), Some("ghcr.io/shop/api"));
    assert_eq!(replicas(&values), Some(3));
    let empty = node("image:\n  repository: \"\"\nreplicaCount: many\n");
    assert_eq!(image(&empty), None);
    assert_eq!(replicas(&empty), None);
}

#[test]
fn a_charts_service_port_comes_from_its_values_and_only_as_a_number() {
    assert_eq!(
        service_port(&node("service:\n  type: ClusterIP\n  port: 80\n")),
        Some(80)
    );
    assert_eq!(
        service_port(&node("service:\n  port: 80\n  targetPort: 8080\n")),
        Some(8080)
    );
    assert_eq!(
        service_port(&node("service:\n  port: 80\n  targetPort: http\n")),
        Some(80)
    );
    assert_eq!(service_port(&node("replicaCount: 1\n")), None);
    assert_eq!(service_port(&node("service:\n  enabled: true\n")), None);
}

#[test]
fn a_charts_service_depends_on_its_data_store_dependencies_and_serves_its_values_port() {
    let chart_file = SourceFile {
        path: Arc::from("charts/reports/Chart.yaml"),
        role: gitaverse_arch_model::FileRole::Deployment,
        text: Arc::from(
            "apiVersion: v2\nname: reports\ntype: application\ndependencies:\n  - name: postgresql\n    repository: https://charts.bitnami.com/bitnami\n  - name: common\n    repository: https://charts.bitnami.com/bitnami\n",
        ),
    };
    let values = SourceFile {
        path: Arc::from("charts/reports/values.yaml"),
        role: gitaverse_arch_model::FileRole::Deployment,
        text: Arc::from("image:\n  repository: reports\nservice:\n  port: 8080\n"),
    };
    let files = [chart_file, values];
    let tree: Vec<gitaverse_arch_model::TreeEntry> = files
        .iter()
        .map(|f| gitaverse_arch_model::TreeEntry {
            path: Arc::clone(&f.path),
            size: None,
        })
        .collect();
    let input = Input::new(&tree, &files);
    let mut facts = Facts::default();
    detect(&input, &mut facts);
    let service = facts
        .services
        .iter()
        .find(|s| &*s.name == "reports")
        .unwrap();
    let depends: Vec<&str> = service.depends_on.iter().map(AsRef::as_ref).collect();
    assert_eq!(depends, ["postgresql"]);
    assert_eq!(service.ports, [8080]);
}
