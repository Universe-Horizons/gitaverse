use super::*;

fn role(path: &str, size: Option<u64>) -> Option<FileRole> {
    wanted(path, size).map(|w| w.role)
}

#[test]
fn schemas_env_files_and_sources_are_wanted() {
    assert_eq!(role("prisma/schema.prisma", None), Some(FileRole::Schema));
    assert_eq!(
        role("prisma/migrations/1_init/migration.sql", None),
        Some(FileRole::Schema)
    );
    assert_eq!(role("db/migrate/001.sql", None), Some(FileRole::Schema));
    assert_eq!(role("schema.sql", None), Some(FileRole::Schema));
    assert_eq!(role("db/schema.sql", None), Some(FileRole::Schema));
    assert_eq!(role("db/seed.sql", None), None);
    assert_eq!(role(".env", None), Some(FileRole::EnvNames));
    assert_eq!(
        role("api/.env.staging.example", None),
        Some(FileRole::EnvNames)
    );
    assert_eq!(role(".envrc", None), None);
    for p in [
        "a.ts",
        "a.tsx",
        "a.mts",
        "a.cts",
        "a.js",
        "a.jsx",
        "a.mjs",
        "a.cjs",
        "src/lib.rs",
    ] {
        assert_eq!(role(p, Some(10)), Some(FileRole::Source), "{p}");
    }
}

#[test]
fn generated_vendored_large_and_declaration_files_are_not() {
    for p in [
        "node_modules/x/index.js",
        "web/dist/app.js",
        "build/x.ts",
        "out/x.js",
        "target/debug/build/x.rs",
        "vendor/a.rs",
        ".next/server/page.js",
        "coverage/lcov.js",
        "src/__generated__/schema.ts",
        "public/app.min.js",
        "types/index.d.ts",
        "pnpm-lock.js",
        "README.md",
        "Cargo.toml",
    ] {
        assert_eq!(role(p, Some(10)), None, "{p}");
    }
    assert_eq!(role("a.ts", Some(MAX_SOURCE_BYTES)), Some(FileRole::Source));
    assert_eq!(role("a.ts", Some(MAX_SOURCE_BYTES + 1)), None);
    assert_eq!(
        wanted("a.ts", None).map(|w| w.max_bytes),
        Some(MAX_SOURCE_BYTES)
    );
}

#[test]
fn sources_of_every_language_are_wanted() {
    for p in [
        "app/main.py",
        "cmd/api/main.go",
        "src/main/java/A.java",
        "src/main/kotlin/A.kt",
        "build.gradle.kts",
        "Api/Program.cs",
        "src/bin/tool.rs",
        "cmd/bin/main.go",
    ] {
        assert_eq!(role(p, Some(10)), Some(FileRole::Source), "{p}");
    }
}

#[test]
fn virtual_environments_and_dotnet_build_folders_are_not() {
    for p in [
        "venv/lib/python3.12/site-packages/stripe/__init__.py",
        "api/.venv/lib/x.py",
        "Api/bin/Debug/net8.0/A.cs",
        "Api/obj/Debug/net8.0/Api.AssemblyInfo.cs",
    ] {
        assert_eq!(role(p, Some(10)), None, "{p}");
    }
    assert_eq!(role("app/main.py", Some(MAX_SOURCE_BYTES + 1)), None);
}
