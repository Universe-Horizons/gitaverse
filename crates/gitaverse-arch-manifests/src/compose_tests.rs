use super::*;

#[test]
fn variants_come_from_the_file_name() {
    assert_eq!(variant("docker-compose.yml"), None);
    assert_eq!(variant("compose.yaml"), None);
    assert_eq!(
        variant("docker-compose.override.yml").as_deref(),
        Some("local")
    );
    assert_eq!(variant("docker-compose.dev.yml").as_deref(), Some("local"));
    assert_eq!(
        variant("compose.development.yaml").as_deref(),
        Some("local")
    );
    assert_eq!(
        variant("docker-compose-local.yml").as_deref(),
        Some("local")
    );
    assert_eq!(
        variant("docker-compose.prod.yml").as_deref(),
        Some("production")
    );
    assert_eq!(
        variant("compose.production.yaml").as_deref(),
        Some("production")
    );
    assert_eq!(
        variant("docker-compose.stage.yml").as_deref(),
        Some("staging")
    );
    assert_eq!(variant("docker-compose.ci.yml").as_deref(), Some("test"));
    assert_eq!(variant("docker-compose.Demo.yml").as_deref(), Some("demo"));
}

#[test]
fn container_ports_in_short_and_long_syntax() {
    let docs = yaml::parse(
        "- 3000\n- \"8080:80\"\n- 127.0.0.1:5432:5432/tcp\n- \"9000-9001:9000-9001\"\n- target: 6379\n  published: 16379\n- ${PORT}:4000\n",
    )
    .unwrap();
    let ports: Vec<Vec<u16>> = docs[0].items().iter().map(|i| container_ports(i)).collect();
    assert_eq!(
        ports,
        [
            vec![3000],
            vec![80],
            vec![5432],
            vec![9000, 9001],
            vec![6379],
            vec![4000]
        ]
    );
}
