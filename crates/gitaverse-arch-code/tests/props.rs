//! Property tests (P): the detectors never panic on arbitrary text, whatever kind of file it is
//! in (and each language's scanners on a file of their own), and `env_names_only` never lets
//! anything after an `=` through.

use std::sync::Arc;

use gitaverse_arch_code::{
    CodeInput, detect, env_names_only, product_by_id, product_of_host, product_of_image,
};
use gitaverse_arch_model::{
    Confidence, Ecosystem, Evidence, FileRole, PackageFact, SourceFile, TreeEntry,
};
use proptest::prelude::*;

/// Paths of every kind the detectors read, with their roles.
const PATHS: [(&str, FileRole); 19] = [
    ("src/app.ts", FileRole::Source),
    ("src/lib.rs", FileRole::Source),
    ("src/lib/tests.rs", FileRole::Source),
    ("prisma/schema.prisma", FileRole::Schema),
    ("db/migrations/001.sql", FileRole::Schema),
    ("schema.sql", FileRole::Schema),
    (".env.example", FileRole::EnvNames),
    ("docker-compose.yml", FileRole::Deployment),
    ("src/server.js", FileRole::Source),
    ("app/main.py", FileRole::Source),
    ("shop/urls.py", FileRole::Source),
    ("shop/models.py", FileRole::Source),
    ("main.go", FileRole::Source),
    ("src/main/java/OrderController.java", FileRole::Source),
    ("src/main/kotlin/WebhookController.kt", FileRole::Source),
    ("Program.cs", FileRole::Source),
    ("src/entities/Order.ts", FileRole::Source),
    ("src/schema.rs", FileRole::Source),
    ("src/entities/order.rs", FileRole::Source),
];

/// One source path per language, for the scanners of that language alone.
const LANGUAGE_PATHS: [&str; 8] = [
    "src/app.ts",
    "src/lib.rs",
    "app/main.py",
    "main.go",
    "src/Main.java",
    "src/Main.kt",
    "build.gradle.kts",
    "Program.cs",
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
        Just("\"\"\"".to_owned()),
        Just("'''".to_owned()),
        Just("#".to_owned()),
        Just("@\"".to_owned()),
        Just("$\"".to_owned()),
        Just("import os\n".to_owned()),
        Just("from django.db import models\n".to_owned()),
        Just("import sqlalchemy\n".to_owned()),
        Just("class M(models.Model):\n    ".to_owned()),
        Just("x = models.ForeignKey(".to_owned()),
        Just("__tablename__ = 't'\n    ".to_owned()),
        Just("c = Column(ForeignKey('t.id'), ".to_owned()),
        Just("y: Mapped[Optional[int]] = mapped_column(".to_owned()),
        Just("relationship('T', secondary=".to_owned()),
        Just("os.environ.get(\"".to_owned()),
        Just("@app.route(\"/x\", methods=[".to_owned()),
        Just("@shared_task\ndef ".to_owned()),
        Just("path(\"x/\", ".to_owned()),
        Just("import (\n\t\"github.com/jackc/pgx/v5\"\n".to_owned()),
        Just("os.Getenv(\"".to_owned()),
        Just("v1 := r.Group(\"/v1\")\n".to_owned()),
        Just("r.GET(\"/x\", ".to_owned()),
        Just("import com.stripe.Stripe;\n".to_owned()),
        Just("@RequestMapping(\"/api\")\nclass C ".to_owned()),
        Just("@GetMapping(value = {\"/a\", ".to_owned()),
        Just("System.getenv(\"".to_owned()),
        Just("using SendGrid;\n".to_owned()),
        Just("[Route(\"api/[controller]\")]\npublic class XController ".to_owned()),
        Just("[HttpGet(\"".to_owned()),
        Just("app.MapGroup(\"/g\")".to_owned()),
        Just("Environment.GetEnvironmentVariable(\"".to_owned()),
        Just("@Entity(\"orders\")\nexport class O ".to_owned()),
        Just("@ManyToOne(() => C)\n@JoinColumn({ name: \"c_id\" })\nc: C;".to_owned()),
        Just("@Column({ nullable: true }) n?: string;".to_owned()),
        Just("diesel::table! { t (id) { id -> Int4, ".to_owned()),
        Just("joinable!(a -> b (b_id));".to_owned()),
        Just("#[sea_orm(table_name = \"t\")]\npub struct Model {".to_owned()),
        Just(
            "#[sea_orm(belongs_to = \"super::c::Entity\", from = \"Column::CId\", to = \""
                .to_owned()
        ),
        Just("é".to_owned()),
        Just("日本".to_owned()),
        "[a-zA-Z_ ]{0,8}",
        any::<String>(),
    ]
}

/// A package without dependencies at `root`.
fn package_at(root: &str) -> PackageFact {
    PackageFact {
        ecosystem: Ecosystem::Other,
        name: Arc::from("p"),
        root: Arc::from(root),
        manifest: Arc::from("manifest"),
        workspace_root: false,
        deps: Vec::new(),
        technology: Vec::new(),
        evidence: Evidence {
            path: Arc::from("manifest"),
            lines: None,
            matched: Arc::from("p"),
            detector: Arc::from("test.package"),
            confidence: Confidence::Exact,
        },
    }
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
        prop_assert_eq!(facts.detectors.len(), 10);
    }

    #[test]
    fn each_languages_scanners_never_panic_on_arbitrary_text(
        text in text(),
        lang in 0..LANGUAGE_PATHS.len(),
    ) {
        let path = LANGUAGE_PATHS[lang];
        let files = [SourceFile {
            path: Arc::from(path),
            role: FileRole::Source,
            text: Arc::from(text.as_str()),
        }];
        let tree = [TreeEntry { path: Arc::from(path), size: None }];
        let packages = [package_at("")];
        let facts = detect(&CodeInput {
            tree: &tree,
            files: &files,
            packages: &packages,
            services: &[],
            images: &[],
        });
        prop_assert_eq!(facts.detectors.len(), 10);
        for e in &facts.entities {
            prop_assert_eq!(e.schema_root.as_ref(), "");
        }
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
        let _ = product_by_id(&text);
    }
}
