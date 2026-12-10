//! Property tests (P): the detectors never panic on arbitrary text, whatever kind of file it is
//! in, and `env_names_only` never lets anything after an `=` through.

use std::sync::Arc;

use gitaverse_arch_code::{CodeInput, detect, env_names_only, product_of_host, product_of_image};
use gitaverse_arch_model::{FileRole, SourceFile, TreeEntry};
use proptest::prelude::*;

/// Paths of every kind the detectors read, with their roles.
const PATHS: [(&str, FileRole); 9] = [
    ("src/app.ts", FileRole::Source),
    ("src/lib.rs", FileRole::Source),
    ("src/lib/tests.rs", FileRole::Source),
    ("prisma/schema.prisma", FileRole::Schema),
    ("db/migrations/001.sql", FileRole::Schema),
    ("schema.sql", FileRole::Schema),
    (".env.example", FileRole::EnvNames),
    ("docker-compose.yml", FileRole::Deployment),
    ("src/server.js", FileRole::Source),
];

/// Pieces of every language, so random texts reach deep into the scanners.
fn piece() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("#[cfg(test)]".to_owned()),
        Just("#![cfg(test)]".to_owned()),
        Just("mod props;".to_owned()),
        Just("{".to_owned()),
        Just("}".to_owned()),
        Just("(".to_owned()),
        Just(")".to_owned()),
        Just(";".to_owned()),
        Just("\"".to_owned()),
        Just("'".to_owned()),
        Just("`".to_owned()),
        Just("${".to_owned()),
        Just("r#\"".to_owned()),
        Just("\"#".to_owned()),
        Just("/*".to_owned()),
        Just("*/".to_owned()),
        Just("//".to_owned()),
        Just("--".to_owned()),
        Just("$$".to_owned()),
        Just("\n".to_owned()),
        Just("=".to_owned()),
        Just("import x from 'stripe';".to_owned()),
        Just("process.env.".to_owned()),
        Just("env::var(\"".to_owned()),
        Just("https://api.".to_owned()),
        Just("://".to_owned()),
        Just("app.post('/webhooks".to_owned()),
        Just("new Worker('q'".to_owned()),
        Just("model M {".to_owned()),
        Just("@relation(fields: [a], references: [".to_owned()),
        Just("CREATE TABLE t (".to_owned()),
        Just("ALTER TABLE t ADD ".to_owned()),
        Just("REFERENCES".to_owned()),
        Just("é".to_owned()),
        Just("日本".to_owned()),
        "[a-zA-Z_ ]{0,8}",
        any::<String>(),
    ]
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(piece(), 0..48).prop_map(|p| p.concat())
}

proptest! {
    #[test]
    fn detect_never_panics_on_arbitrary_text(texts in prop::collection::vec(text(), PATHS.len())) {
        let files: Vec<SourceFile> = PATHS
            .iter()
            .zip(&texts)
            .map(|((path, role), text)| SourceFile {
                path: Arc::from(*path),
                role: *role,
                text: Arc::from(text.as_str()),
            })
            .collect();
        let tree: Vec<TreeEntry> = PATHS
            .iter()
            .map(|(path, _)| TreeEntry { path: Arc::from(*path), size: None })
            .collect();
        let facts = detect(&CodeInput {
            tree: &tree,
            files: &files,
            packages: &[],
            services: &[],
            images: &[],
        });
        prop_assert_eq!(facts.detectors.len(), 5);
    }

    #[test]
    fn env_names_only_never_returns_text_after_an_equals_sign(text in text()) {
        let out = env_names_only(&text);
        prop_assert_eq!(out.split('\n').count(), text.split('\n').count());
        for line in out.split('\n') {
            prop_assert!(
                line.is_empty() || (line.ends_with('=') && line.matches('=').count() == 1),
                "line {:?}",
                line
            );
        }
    }

    #[test]
    fn env_names_only_is_idempotent(text in text()) {
        let once = env_names_only(&text);
        prop_assert_eq!(env_names_only(&once), once);
    }

    #[test]
    fn product_lookups_never_panic(text in any::<String>()) {
        let _ = product_of_image(&text);
        let _ = product_of_host(&text);
    }
}
