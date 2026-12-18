use gitaverse_arch_model::TreeEntry;

use super::*;

#[test]
fn the_stacks_are_the_stack_files_beside_the_project() {
    let tree: Vec<TreeEntry> = [
        "infra/Pulumi.yaml",
        "infra/Pulumi.prod.yaml",
        "infra/Pulumi.dev.yaml",
        "infra/Pulumi.staging.yml",
        "infra/Pulumi..yaml",
        "infra/sub/Pulumi.qa.yaml",
        "Pulumi.root.yaml",
    ]
    .iter()
    .map(|p| TreeEntry {
        path: Arc::from(*p),
        size: None,
    })
    .collect();
    let input = Input::new(&tree, &[]);
    let names: Vec<&str> = stacks(&input, "infra").into_iter().map(|s| s.0).collect();
    assert_eq!(names, ["dev", "prod", "staging"]);
    assert_eq!(stacks(&input, "").len(), 1);
}
