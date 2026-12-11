use gitaverse_arch_model::TreeEntry;

use super::*;

fn input_of(paths: &[&str]) -> Vec<TreeEntry> {
    paths
        .iter()
        .map(|p| TreeEntry {
            path: Arc::from(*p),
            size: None,
        })
        .collect()
}

#[test]
fn environments_come_from_the_path_or_the_values_files_beside() {
    let tree = input_of(&[
        "infra/main.tf",
        "infra/staging.tfvars",
        "infra/prod.tfvars.json",
        "infra/terraform.tfvars",
        "infra/local.auto.tfvars",
        "infra/sub/qa.tfvars",
        "live/environments/prod/eu/main.tf",
    ]);
    let input = Input::new(&tree, &[]);
    let names = |dir: &str| -> Vec<(String, Option<String>)> {
        environments_of(&input, dir)
            .into_iter()
            .map(|e| (e.name, e.values_file))
            .collect()
    };
    assert_eq!(
        names("infra"),
        [
            ("prod".to_owned(), Some("infra/prod.tfvars.json".to_owned())),
            (
                "staging".to_owned(),
                Some("infra/staging.tfvars".to_owned())
            ),
        ]
    );
    assert_eq!(
        names("live/environments/prod/eu"),
        [("prod".to_owned(), None)]
    );
    assert_eq!(names("live").len(), 0);
}

#[test]
fn a_store_needs_a_literal_engine_the_catalogue_knows() {
    let blocks = hcl::scan(
        "resource \"aws_db_instance\" \"a\" {\n  engine = \"postgres\"\n}\nresource \"aws_db_instance\" \"b\" {\n  engine = var.engine\n}\nresource \"aws_db_instance\" \"c\" {\n  engine = \"oracle-ee\"\n}\nresource \"aws_elasticache_replication_group\" \"d\" {\n  description = \"x\"\n}\nresource \"aws_s3_bucket\" \"e\" {}\nresource \"aws_kinesis_stream\" \"f\" {}\n",
    );
    let found: Vec<Option<String>> = blocks
        .iter()
        .map(|b| store("main.tf", b).and_then(|u| u.product.map(|p| p.to_string())))
        .collect();
    assert_eq!(
        found,
        [
            Some("postgresql".to_owned()),
            None,
            None,
            None,
            Some("aws-s3".to_owned()),
            None
        ]
    );
}

#[test]
fn providers_and_backends_name_their_cloud() {
    assert_eq!(cloud_of("aws"), "AWS");
    assert_eq!(cloud_of("google-beta"), "Google Cloud");
    assert_eq!(cloud_of("gcs"), "Google Cloud");
    assert_eq!(cloud_of("azurerm"), "Azure");
    assert_eq!(cloud_of("cloudflare"), "Terraform");
}
