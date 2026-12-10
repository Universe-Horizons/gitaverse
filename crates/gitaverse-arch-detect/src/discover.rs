//! The whole pure pipeline: test data and test code left out, every detector, assembly and the
//! coverage.

use gitaverse_arch_code::CodeInput;
use gitaverse_arch_model::{ArchModel, NoteKind, SourceFile, TreeEntry};
use gitaverse_kernel::Result;

use crate::DiscoverOptions;
use crate::assemble::{assemble, note};
use crate::plan::{is_test_source, left_out_counts};
use crate::walk::is_test_data;

pub(crate) fn discover(
    tree: &[TreeEntry],
    files: &[SourceFile],
    options: &DiscoverOptions,
) -> Result<ArchModel> {
    let (test_data, test_code) = left_out_counts(tree);
    let listed = u64::try_from(tree.len()).unwrap_or(u64::MAX);
    let tree: Vec<TreeEntry> = tree
        .iter()
        .filter(|t| !is_test_data(&t.path))
        .cloned()
        .collect();
    let files: Vec<SourceFile> = files
        .iter()
        .filter(|f| !is_test_data(&f.path) && !is_test_source(&f.path, f.role))
        .cloned()
        .collect();

    let mut facts = gitaverse_arch_manifests::detect(&tree, &files);
    let code = gitaverse_arch_code::detect(&CodeInput {
        tree: &tree,
        files: &files,
        packages: &facts.packages,
        services: &facts.services,
        images: &facts.images,
    });
    facts.extend(code);
    if test_data > 0 {
        facts.notes.push(note(
            NoteKind::Coverage,
            format!(
                "{test_data} {} in test data folders (fixtures, testdata, golden, snapshots) {} not read.",
                if test_data == 1 { "file" } else { "files" },
                if test_data == 1 { "was" } else { "were" }
            ),
            Vec::new(),
            Vec::new(),
        ));
    }
    if test_code > 0 {
        facts.notes.push(note(
            NoteKind::Coverage,
            format!(
                "{test_code} test source {} (tests folders, tests.rs, *.test.*) {} not read.",
                if test_code == 1 { "file" } else { "files" },
                if test_code == 1 { "was" } else { "were" }
            ),
            Vec::new(),
            Vec::new(),
        ));
    }

    let mut model = assemble(facts, options)?;
    model.coverage.files_listed = listed;
    model.coverage.files_read = u64::try_from(files.len()).unwrap_or(u64::MAX);
    model.coverage.bytes_read = files
        .iter()
        .map(|f| u64::try_from(f.text.len()).unwrap_or(u64::MAX))
        .fold(0, u64::saturating_add);
    Ok(model)
}
