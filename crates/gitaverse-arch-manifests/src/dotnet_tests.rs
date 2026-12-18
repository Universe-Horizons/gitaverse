use gitaverse_arch_model::{FileRole, SourceFile, TreeEntry};

use super::*;

fn run(files: &[(&str, &str)], tree: &[&str]) -> Facts {
    let files: Vec<SourceFile> = files
        .iter()
        .map(|(path, text)| SourceFile {
            path: Arc::from(*path),
            role: FileRole::Manifest,
            text: Arc::from(*text),
        })
        .collect();
    let tree: Vec<TreeEntry> = tree
        .iter()
        .map(|p| TreeEntry {
            path: Arc::from(*p),
            size: None,
        })
        .collect();
    let input = Input::new(&tree, &files);
    let mut facts = Facts::default();
    detect(&input, &mut facts);
    facts
}

const API: &str = r#"<Project Sdk="Microsoft.NET.Sdk.Web">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Stripe.net" Version="45.0.0" />
    <PackageReference Include="SendGrid">
      <Version>9.29.3</Version>
    </PackageReference>
    <ProjectReference Include="..\Shop.Core\Shop.Core.csproj" />
  </ItemGroup>
</Project>
"#;

const TESTS: &str = r#"<Project Sdk="Microsoft.NET.Sdk">
  <ItemGroup>
    <PackageReference Include="Microsoft.NET.Test.Sdk" Version="17.10.0" />
    <PackageReference Include="xunit" Version="2.8.1" />
    <ProjectReference Include="../Shop.Api/Shop.Api.csproj" />
  </ItemGroup>
</Project>
"#;

#[test]
fn references_name_packages_as_written_and_projects_as_members() {
    let facts = run(
        &[
            ("src/Shop.Api/Shop.Api.csproj", API),
            (
                "src/Shop.Core/Shop.Core.csproj",
                "<Project Sdk=\"Microsoft.NET.Sdk\"></Project>",
            ),
            ("src/Shop.Tests/Shop.Tests.csproj", TESTS),
        ],
        &[],
    );
    let deps = |name: &str| -> Vec<(String, DepKind, Option<String>)> {
        facts
            .packages
            .iter()
            .find(|p| &*p.name == name)
            .unwrap()
            .deps
            .iter()
            .map(|d| {
                (
                    d.name.to_string(),
                    d.kind,
                    d.member_root.as_deref().map(str::to_owned),
                )
            })
            .collect()
    };
    assert_eq!(
        deps("Shop.Api"),
        [
            ("Stripe.net".to_owned(), DepKind::Normal, None),
            ("SendGrid".to_owned(), DepKind::Normal, None),
            (
                "Shop.Core".to_owned(),
                DepKind::Normal,
                Some("src/Shop.Core".to_owned())
            ),
        ]
    );
    // Everything a test project references is for the tests.
    assert!(
        deps("Shop.Tests")
            .iter()
            .all(|(_, kind, _)| *kind == DepKind::Dev)
    );
    let kinds: Vec<(&str, ContainerKind)> = facts
        .deployables
        .iter()
        .map(|d| (&*d.name, d.kind))
        .collect();
    assert_eq!(kinds, [("Shop.Api", ContainerKind::Api)]);
    assert_eq!(
        &*facts.deployables[0].evidence.matched,
        "Sdk Microsoft.NET.Sdk.Web"
    );
}

#[test]
fn the_sdk_and_the_output_type_decide_the_kind() {
    let facts = run(
        &[
            (
                "jobs/Jobs.csproj",
                "<Project Sdk=\"Microsoft.NET.Sdk.Worker\"><PropertyGroup><OutputType>Exe</OutputType></PropertyGroup></Project>",
            ),
            (
                "tool/Tool.fsproj",
                "<Project>\n  <Sdk Name=\"Microsoft.NET.Sdk\" />\n  <PropertyGroup>\n    <OutputType>Exe</OutputType>\n  </PropertyGroup>\n</Project>\n",
            ),
            (
                "ui/Ui.csproj",
                "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>WinExe</OutputType></PropertyGroup></Project>",
            ),
            (
                "unit/Unit.csproj",
                "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType><IsTestProject>true</IsTestProject></PropertyGroup></Project>",
            ),
        ],
        &[],
    );
    let kinds: Vec<(&str, ContainerKind, &str)> = facts
        .deployables
        .iter()
        .map(|d| (&*d.name, d.kind, &*d.evidence.matched))
        .collect();
    assert_eq!(
        kinds,
        [
            (
                "Jobs",
                ContainerKind::Worker,
                "Sdk Microsoft.NET.Sdk.Worker"
            ),
            ("Tool", ContainerKind::Cli, "OutputType Exe"),
            ("Ui", ContainerKind::Desktop, "OutputType WinExe"),
        ]
    );
    let tool = facts.packages.iter().find(|p| &*p.name == "Tool").unwrap();
    assert_eq!(&*tool.technology, [Arc::from(".NET"), Arc::from("F#")]);
}

#[test]
fn a_solution_lists_its_projects_and_says_which_are_missing() {
    let sln = "Microsoft Visual Studio Solution File, Format Version 12.00\r\nProject(\"{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}\") = \"Shop.Api\", \"src\\Shop.Api\\Shop.Api.csproj\", \"{11111111-1111-1111-1111-111111111111}\"\r\nEndProject\r\nProject(\"{2150E333-8FDC-42A3-9474-1A3956D46DE8}\") = \"tests\", \"tests\", \"{22222222-2222-2222-2222-222222222222}\"\r\nEndProject\r\nProject(\"{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}\") = \"Old\", \"src\\Old\\Old.csproj\", \"{33333333-3333-3333-3333-333333333333}\"\r\nEndProject\r\n";
    assert_eq!(
        solution_projects(sln),
        [
            ("src/Shop.Api/Shop.Api.csproj".to_owned(), 2),
            ("src/Old/Old.csproj".to_owned(), 6),
        ]
    );
    let facts = run(
        &[("Shop.sln", sln), ("src/Shop.Api/Shop.Api.csproj", API)],
        &[],
    );
    assert_eq!(facts.notes.len(), 1);
    assert_eq!(
        &*facts.notes[0].text,
        "Shop.sln lists a project the tree does not hold: src/Old/Old.csproj"
    );
}

#[test]
fn a_broken_project_file_is_a_note() {
    let facts = run(&[("A/A.csproj", "<Project>\n<ItemGroup>\n")], &[]);
    assert_eq!(facts.packages, []);
    assert_eq!(facts.notes.len(), 1);
}
