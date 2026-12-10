use super::*;

#[test]
fn comments_are_masked_and_strings_and_lines_kept() {
    let text = "a // x \"y\"\n/* b\n c */ d \"//e\" '/*f'\ng \"\"\"h // i\n\"\"\"";
    let masked = mask_comments(text);
    assert_eq!(masked.len(), text.len());
    assert_eq!(
        masked,
        "a         \n    \n      d \"//e\" '/*f'\ng \"\"\"h // i\n\"\"\""
    );
}

#[test]
fn configurations_have_their_kinds() {
    for (name, kind) in [
        ("implementation", Some(DepKind::Normal)),
        ("api", Some(DepKind::Normal)),
        ("runtimeOnly", Some(DepKind::Normal)),
        ("debugImplementation", Some(DepKind::Normal)),
        ("testImplementation", Some(DepKind::Dev)),
        ("testRuntimeOnly", Some(DepKind::Dev)),
        ("androidTestImplementation", Some(DepKind::Dev)),
        ("developmentOnly", Some(DepKind::Dev)),
        ("annotationProcessor", Some(DepKind::Build)),
        ("kapt", Some(DepKind::Build)),
        ("ksp", Some(DepKind::Build)),
        ("classpath", Some(DepKind::Build)),
        ("id", None),
        ("version", None),
    ] {
        assert_eq!(configuration_kind(name), kind, "{name}");
    }
}

#[test]
fn dependency_lines_in_both_quote_styles_and_forms() {
    let artifact = |s: &str| DepTarget::Artifact(s.to_owned());
    for (line, expected) in [
        (
            "    implementation(\"com.stripe:stripe-java:24.0.0\")",
            Some((
                "implementation",
                DepKind::Normal,
                artifact("com.stripe:stripe-java"),
            )),
        ),
        (
            "    implementation 'org.springframework.boot:spring-boot-starter-web'",
            Some((
                "implementation",
                DepKind::Normal,
                artifact("org.springframework.boot:spring-boot-starter-web"),
            )),
        ),
        (
            "  testImplementation \"junit:junit:4.13.2\"",
            Some(("testImplementation", DepKind::Dev, artifact("junit:junit"))),
        ),
        (
            "  compileOnly group: 'org.projectlombok', name: 'lombok', version: '1.18.32'",
            Some((
                "compileOnly",
                DepKind::Normal,
                artifact("org.projectlombok:lombok"),
            )),
        ),
        (
            "  kapt(\"com.google.dagger:dagger-compiler:2.51\")",
            Some((
                "kapt",
                DepKind::Build,
                artifact("com.google.dagger:dagger-compiler"),
            )),
        ),
        (
            "  implementation(project(\":core\"))",
            Some((
                "implementation",
                DepKind::Normal,
                DepTarget::Project(":core".to_owned()),
            )),
        ),
        (
            "  implementation project(path: ':shared')",
            Some((
                "implementation",
                DepKind::Normal,
                DepTarget::Project(":shared".to_owned()),
            )),
        ),
        (
            "  implementation(platform(\"org.springframework.boot:spring-boot-dependencies:3.3.0\"))",
            None,
        ),
        ("  implementation(libs.stripe)", None),
        ("  implementation files('libs/a.jar')", None),
        ("  id(\"org.springframework.boot\") version \"3.3.0\"", None),
    ] {
        let got = dependency_of_line(line);
        let want = expected.map(|(c, k, t)| (c.to_owned(), k, t));
        assert_eq!(got, want, "{line}");
    }
}

#[test]
fn settings_name_the_root_and_include_projects_in_every_form() {
    let groovy = "rootProject.name = 'shop'\ninclude ':api',\n    ':libs:core'\ninclude 'worker' // the worker\n// include ':old'\nproject(':worker').projectDir = file('services/worker')\n";
    let s = settings("settings.gradle", groovy);
    assert_eq!(s.root_name, Some(("shop".to_owned(), 1)));
    let includes: Vec<(&str, &str, u32)> = s
        .includes
        .iter()
        .map(|(p, d, l)| (p.as_str(), d.as_str(), *l))
        .collect();
    assert_eq!(
        includes,
        [
            (":api", "api", 2),
            (":libs:core", "libs/core", 3),
            ("worker", "services/worker", 4),
        ]
    );
    let kotlin =
        "rootProject.name = \"app\"\ninclude(\n    \":app\",\n    \":feature:login\",\n)\n";
    let s = settings("android/settings.gradle.kts", kotlin);
    let dirs: Vec<&str> = s.includes.iter().map(|(_, d, _)| d.as_str()).collect();
    assert_eq!(dirs, ["android/app", "android/feature/login"]);
    assert_eq!(
        s.dir_of_project(":feature:login").as_deref(),
        Some("android/feature/login")
    );
}

#[test]
fn only_the_projects_own_dependencies_and_plugins_are_read() {
    let script = r#"plugins {
    id("com.android.application") version "8.4.1" apply false
    `java-library`
    kotlin("jvm") version "2.0.0"
    id("application")
}

subprojects {
    dependencies {
        implementation("org.slf4j:slf4j-api:2.0.13")
    }
}

dependencies {
    constraints {
        implementation("com.fasterxml.jackson.core:jackson-databind:2.17.1")
    }
    implementation("io.ktor:ktor-server-netty:2.3.11") {
        exclude(group = "x")
    }
    testImplementation(kotlin("test"))
}

application {
    mainClass.set("shop.MainKt")
}
"#;
    let project = build("build.gradle.kts", script, None).unwrap();
    let ids: Vec<&str> = project.plugins.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        ["java-library", "org.jetbrains.kotlin.jvm", "application"]
    );
    let deps: Vec<&Coord> = project.deps.iter().map(|d| &d.coord).collect();
    assert_eq!(
        deps,
        [&Coord::Artifact("io.ktor:ktor-server-netty".to_owned())]
    );
    assert_eq!(project.main_class.map(|m| m.lines), Some((25, 25)));
    assert_eq!(project.name, "app");
    assert_eq!(project.name_at.3, Confidence::Guess);
}
