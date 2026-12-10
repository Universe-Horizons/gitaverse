use super::*;

fn entities(text: &str) -> Vec<EntityFact> {
    let mut out = Vec::new();
    let mut env = Vec::new();
    detect(&[("db/schema.prisma", text)], &mut out, &mut env);
    out
}

#[test]
fn a_model_with_keys_references_and_mapped_names() {
    let text = r#"
datasource db {
  provider = "mysql"
  url      = env("DB_URL")
}
model A {
  id   String @id @default(cuid()) // the key
  bs   B[]
  @@map("as")
}
model B {
  aId  String
  n    Int?    @unique
  a    A       @relation(fields: [aId], references: [id])
  @@unique([n])
}
"#;
    let e = entities(text);
    assert_eq!(e.len(), 2);
    let a = &e[0];
    assert_eq!(a.name.as_ref(), "A");
    assert_eq!(a.provider.as_deref(), Some("mysql"));
    assert_eq!(a.schema_root.as_ref(), "db");
    assert_eq!(a.evidence.matched.as_ref(), "model A @@map(\"as\")");
    assert_eq!(a.fields.len(), 1);
    assert!(a.fields[0].primary);
    let b = &e[1];
    let names: Vec<&str> = b.fields.iter().map(|f| f.name.as_ref()).collect();
    assert_eq!(names, ["aId", "n"]);
    assert_eq!(
        b.fields[0].references,
        Some((Arc::from("A"), Arc::from("id")))
    );
    assert!(b.fields[1].nullable && b.fields[1].unique);
}

#[test]
fn composite_keys_and_files_of_one_directory_share_the_provider() {
    let mut out = Vec::new();
    let mut env = Vec::new();
    detect(
        &[
            (
                "p/schema/main.prisma",
                "datasource db {\n  provider = \"sqlite\"\n}\n",
            ),
            (
                "p/schema/line.prisma",
                "model Line {\n  a Int\n  b Int\n  @@id([a, b])\n}\n",
            ),
        ],
        &mut out,
        &mut env,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].provider.as_deref(), Some("sqlite"));
    assert!(out[0].fields.iter().all(|f| f.primary));
}

#[test]
fn attributes_are_matched_whole() {
    assert!(has_attr("@id @default(1)", "@id"));
    assert!(!has_attr("@identity", "@id"));
    assert!(has_attr("@unique(map: \"x\")", "@unique"));
}
