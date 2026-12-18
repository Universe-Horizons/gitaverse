use super::*;

fn tables(files: &[(&str, &str)]) -> Vec<EntityFact> {
    let mut out = Vec::new();
    detect(files, &BTreeSet::new(), &mut out);
    out
}

#[test]
fn the_tokenizer_handles_strings_identifiers_comments_and_dollar_quotes() {
    let text =
        "a 'b''c' \"d\"\"e\" `f` -- g\n/* h /* i */ j */ $$ k; $$ $t$ l $t$ $1 E'm\\'n' 2.5;";
    let toks = tokenize(text);
    let quoted: Vec<&Tok> = toks
        .iter()
        .map(|t| &t.tok)
        .filter(|t| matches!(t, Tok::Quoted(_)))
        .collect();
    assert_eq!(
        quoted,
        [
            &Tok::Quoted("d\"e".to_owned()),
            &Tok::Quoted("f".to_owned())
        ]
    );
    assert_eq!(toks.iter().filter(|t| t.tok == Tok::Str).count(), 4);
    assert_eq!(statements(&toks).len(), 1);
}

#[test]
fn migrations_apply_in_path_order() {
    let e = tables(&[
        (
            "m/migrations/2_b.sql",
            "ALTER TABLE t ADD COLUMN b INT; ALTER TABLE t RENAME TO u;",
        ),
        (
            "m/migrations/1_a.sql",
            "CREATE TABLE t (a INT PRIMARY KEY);",
        ),
        (
            "m/migrations/3_c.sql",
            "CREATE TEMP TABLE scratch (x INT); CREATE TABLE v (id INT, t_a INT, FOREIGN KEY (t_a) REFERENCES u);",
        ),
    ]);
    let names: Vec<&str> = e.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names, ["u", "v"]);
    let cols: Vec<&str> = e[0].fields.iter().map(|f| f.name.as_ref()).collect();
    assert_eq!(cols, ["a", "b"]);
    assert_eq!(
        e[1].fields[1].references,
        Some((Arc::from("u"), Arc::from("a")))
    );
    assert!(e.iter().all(|t| t.schema_root.as_ref() == "m/migrations"));
}

#[test]
fn migrations_beside_a_prisma_schema_are_skipped() {
    let known: BTreeSet<&str> = ["svc/prisma/schema.prisma"].into_iter().collect();
    let mut out = Vec::new();
    detect(
        &[(
            "svc/prisma/migrations/1_init/migration.sql",
            "CREATE TABLE t (a INT);",
        )],
        &known,
        &mut out,
    );
    assert_eq!(out, []);
    assert_eq!(
        migrations_dir("svc/prisma/migrations/1_init/migration.sql"),
        Some("svc/prisma/migrations")
    );
    assert_eq!(migrations_dir("db/migrate/x.sql"), Some("db/migrate"));
    assert_eq!(migrations_dir("db/x.sql"), None);
}

#[test]
fn a_schema_file_is_a_schema_of_its_own() {
    let e = tables(&[
        (
            "db/schema.sql",
            "CREATE TABLE a (id INT NOT NULL, CONSTRAINT a_pk PRIMARY KEY (id), UNIQUE (id));",
        ),
        ("other/schema.sql", "CREATE TABLE a (x TEXT);"),
    ]);
    assert_eq!(e.len(), 2);
    assert!(e[0].fields[0].primary && e[0].fields[0].unique);
    assert_eq!(e[1].schema_root.as_ref(), "other");
}

#[test]
fn broken_sql_gives_what_it_can() {
    let e = tables(&[(
        "schema.sql",
        "CREATE TABLE (; CREATE TABLE ok (a INT REFERENCES; ALTER TABLE nowhere ADD x INT; DROP TABLE",
    )]);
    let names: Vec<&str> = e.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names, ["ok"]);
}
