use super::*;

#[test]
fn engines_name_their_products() {
    for (engine, id) in [
        ("postgres", "postgresql"),
        ("aurora-postgresql", "postgresql"),
        ("POSTGRES_16", "postgresql"),
        ("mysql", "mysql"),
        ("aurora-mysql", "mysql"),
        ("aurora", "mysql"),
        ("MYSQL_8_0", "mysql"),
        ("mariadb", "mariadb"),
    ] {
        assert_eq!(database_engine(engine), Some(id), "{engine}");
    }
    for engine in [
        "oracle-ee",
        "sqlserver-ex",
        "SQLSERVER_2019_STANDARD",
        "",
        "var.engine",
    ] {
        assert_eq!(database_engine(engine), None, "{engine}");
    }
    assert_eq!(cache_engine("redis"), Some("redis"));
    assert_eq!(cache_engine("memcached"), Some("memcached"));
    assert_eq!(cache_engine("valkey"), None);
}

#[test]
fn every_product_of_the_table_is_a_use_with_the_catalogues_words() {
    for (id, ..) in PRODUCTS {
        let u = infrastructure_use(id, "main.tf", (1, 2), "terraform.resource", "x").unwrap();
        assert_eq!(u.product.as_deref(), Some(id));
        assert_eq!(u.host, None);
        assert_eq!(u.via, UseVia::Infrastructure);
        assert_eq!(u.evidence.confidence, Confidence::Heuristic);
    }
    let dynamo = infrastructure_use("aws-dynamodb", "t.yaml", (1, 1), "d", "x").unwrap();
    assert_eq!(&*dynamo.name, "Amazon DynamoDB");
    assert_eq!(dynamo.category, ExternalCategory::Database);
    assert_eq!(&*dynamo.label, "HTTPS/JSON");
    assert_eq!(infrastructure_use("mongodb", "t", (1, 1), "d", "x"), None);
}
