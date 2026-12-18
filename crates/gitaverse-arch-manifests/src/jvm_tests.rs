use gitaverse_arch_model::{FileRole, SourceFile, TreeEntry};

use super::*;

fn run(files: &[(&str, &str)]) -> Facts {
    let files: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile {
            path: Arc::from(*path),
            role: FileRole::Manifest,
            text: Arc::from(*text),
        })
        .collect();
    let tree: Vec<TreeEntry> = Vec::new();
    let input = Input::new(&tree, &files);
    let mut facts = Facts::default();
    detect(&input, &mut facts);
    facts
}

fn deps_of<'f>(facts: &'f Facts, name: &str) -> Vec<(&'f str, DepKind, Option<&'f str>)> {
    facts
        .packages
        .iter()
        .find(|p| &*p.name == name)
        .unwrap()
        .deps
        .iter()
        .map(|d| (&*d.name, d.kind, d.member_root.as_deref()))
        .collect()
}

const PARENT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
  <modelVersion>4.0.0</modelVersion>
  <groupId>com.acme</groupId>
  <artifactId>shop-parent</artifactId>
  <packaging>pom</packaging>
  <modules>
    <module>api</module>
    <module>core</module>
  </modules>
  <dependencyManagement>
    <dependencies>
      <dependency>
        <groupId>com.stripe</groupId>
        <artifactId>stripe-java</artifactId>
        <version>26.0.0</version>
      </dependency>
    </dependencies>
  </dependencyManagement>
</project>
"#;

const API: &str = r"<project>
  <parent>
    <groupId>com.acme</groupId>
    <artifactId>shop-parent</artifactId>
  </parent>
  <artifactId>api</artifactId>
  <dependencies>
    <dependency>
      <groupId>org.springframework.boot</groupId>
      <artifactId>spring-boot-starter-web</artifactId>
    </dependency>
    <dependency>
      <groupId>${project.groupId}</groupId>
      <artifactId>core</artifactId>
    </dependency>
    <dependency>
      <groupId>com.stripe</groupId>
      <artifactId>stripe-java</artifactId>
    </dependency>
    <dependency>
      <groupId>org.junit.jupiter</groupId>
      <artifactId>junit-jupiter</artifactId>
      <scope>test</scope>
    </dependency>
  </dependencies>
</project>
";

const CORE: &str = "<project><parent><groupId>com.acme</groupId><artifactId>shop-parent</artifactId></parent><artifactId>core</artifactId></project>";

#[test]
fn a_pom_inherits_its_group_and_names_its_modules() {
    let facts = run(&[
        ("pom.xml", PARENT),
        ("api/pom.xml", API),
        ("core/pom.xml", CORE),
    ]);
    assert_eq!(
        deps_of(&facts, "shop-parent"),
        [],
        "dependencyManagement only pins"
    );
    assert_eq!(
        deps_of(&facts, "api"),
        [
            (
                "org.springframework.boot:spring-boot-starter-web",
                DepKind::Normal,
                None
            ),
            ("com.acme:core", DepKind::Normal, Some("core")),
            ("com.stripe:stripe-java", DepKind::Normal, None),
            ("org.junit.jupiter:junit-jupiter", DepKind::Dev, None),
        ]
    );
    let parent = facts
        .packages
        .iter()
        .find(|p| &*p.name == "shop-parent")
        .unwrap();
    assert!(parent.workspace_root);
    assert_eq!(parent.ecosystem, Ecosystem::Maven);
    assert_eq!(
        &*facts.packages[0].evidence.matched,
        "project \"com.acme:api\""
    );
    let names: Vec<(&str, ContainerKind)> = facts
        .deployables
        .iter()
        .map(|d| (&*d.name, d.kind))
        .collect();
    assert_eq!(
        names,
        [("api", ContainerKind::Api)],
        "no aggregator, no library"
    );
    assert_eq!(
        &*facts.deployables[0].technology,
        [Arc::from("Java"), Arc::from("Spring Boot")]
    );
}

#[test]
fn a_broken_pom_is_a_note() {
    let facts = run(&[("pom.xml", "<project>\n<artifactId>x</artifactId>\n<oops>\n")]);
    assert_eq!(facts.packages, []);
    assert_eq!(facts.notes.len(), 1);
}

#[test]
fn gradle_kinds_come_from_plugins_frameworks_and_main_classes() {
    let facts = run(&[
        (
            "settings.gradle.kts",
            "rootProject.name = \"shop\"\ninclude(\":mobile\", \":jobs\", \":tool\", \":core\")\n",
        ),
        (
            "mobile/build.gradle.kts",
            "plugins {\n    id(\"com.android.application\")\n    kotlin(\"android\")\n}\ndependencies {\n    implementation(project(\":core\"))\n    androidTestImplementation(\"androidx.test:runner:1.5.2\")\n}\n",
        ),
        (
            "jobs/build.gradle",
            "plugins { id 'java' }\ndependencies {\n    implementation 'org.springframework.boot:spring-boot-starter-amqp'\n    implementation libs.stripe\n}\n",
        ),
        ("tool/build.gradle", "apply plugin: 'application'\n"),
        ("core/build.gradle", "plugins {\n    id 'java-library'\n}\n"),
    ]);
    let kinds: Vec<(&str, ContainerKind)> = facts
        .deployables
        .iter()
        .map(|d| (&*d.name, d.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("jobs", ContainerKind::Worker),
            ("mobile", ContainerKind::Mobile),
            ("tool", ContainerKind::Cli),
        ]
    );
    assert_eq!(
        deps_of(&facts, "mobile"),
        [
            ("core", DepKind::Normal, Some("core")),
            ("androidx.test:runner", DepKind::Dev, None),
        ]
    );
    assert_eq!(
        deps_of(&facts, "jobs"),
        [(
            "org.springframework.boot:spring-boot-starter-amqp",
            DepKind::Normal,
            None
        )],
        "a version-catalogue alias has no coordinates"
    );
    let mobile = facts
        .packages
        .iter()
        .find(|p| &*p.name == "mobile")
        .unwrap();
    assert_eq!(mobile.ecosystem, Ecosystem::Gradle);
    assert_eq!(
        &*mobile.technology,
        [Arc::from("Kotlin"), Arc::from("Android")]
    );
    assert_eq!(&*mobile.evidence.path, "settings.gradle.kts");
}

#[test]
fn frameworks_match_whole_artifacts_or_their_families() {
    assert_eq!(
        framework("io.ktor:ktor-server-netty"),
        Some((Role::Api, "Ktor"))
    );
    assert_eq!(framework("io.ktor:ktor-server"), Some((Role::Api, "Ktor")));
    assert_eq!(framework("io.ktor:ktor-client-core"), None);
    assert_eq!(
        framework("io.quarkus:quarkus-resteasy-reactive"),
        Some((Role::Api, "Quarkus"))
    );
    assert_eq!(
        framework("org.springframework.boot:spring-boot-starter-web"),
        Some((Role::Api, "Spring Boot"))
    );
    assert_eq!(
        framework("org.springframework.boot:spring-boot-starter-web-services"),
        None
    );
}
