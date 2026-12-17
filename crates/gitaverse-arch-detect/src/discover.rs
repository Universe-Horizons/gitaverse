//! The whole pure pipeline: test data, test code, build scripts, benches, examples and the
//! deployment files of examples left out, every detector, assembly and the coverage.
//!
//! Up to four coverage notes count what was left out: test-data files, test source files,
//! build, bench and example source files, and deployment files under examples. These notes name
//! nothing and cite nothing on purpose (no `about`, no evidence): the export leaves such a note
//! out, because a count that changes whenever a file is added does not belong in an exported
//! document. The model and the view still show them.

use gitaverse_arch_code::CodeInput;
use gitaverse_arch_model::{ArchModel, NoteKind, SourceFile, TreeEntry};
use gitaverse_kernel::Result;

use crate::DiscoverOptions;
use crate::assemble::{assemble, note};
use crate::plan::{
    LeftOut, cargo_dirs, is_build_bench_or_example, is_example_deployment, is_test_source,
    left_out_counts, wanted_by_detectors,
};
use crate::walk::is_test_data;

pub(crate) fn discover(
    tree: &[TreeEntry],
    files: &[SourceFile],
    options: &DiscoverOptions,
) -> Result<ArchModel> {
    let LeftOut {
        test_data,
        test_code,
        not_the_program,
        example_deployments,
    } = left_out_counts(tree);
    let listed = u64::try_from(tree.len()).unwrap_or(u64::MAX);
    let cargo = cargo_dirs(tree);
    let files: Vec<SourceFile> = files
        .iter()
        .filter(|f| {
            !is_test_data(&f.path)
                && !is_test_source(&f.path, f.role)
                && !is_build_bench_or_example(&f.path, f.role, &cargo)
                && !is_example_deployment(&f.path, f.role)
        })
        .cloned()
        .collect();
    // The detectors see no deployment file of an example in the tree either: no fact comes from
    // one, and a detector is not counted as found because of one.
    let tree: Vec<TreeEntry> = tree
        .iter()
        .filter(|t| {
            !is_test_data(&t.path)
                && !wanted_by_detectors(&t.path, t.size)
                    .is_some_and(|w| is_example_deployment(&w.path, w.role))
        })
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
    if not_the_program > 0 {
        facts.notes.push(note(
            NoteKind::Coverage,
            if not_the_program == 1 {
                "1 build, bench or example source file (build.rs, benches, examples) was not read."
                    .to_owned()
            } else {
                format!(
                    "{not_the_program} build, bench and example source files (build.rs, benches, examples) were not read."
                )
            },
            Vec::new(),
            Vec::new(),
        ));
    }
    if example_deployments > 0 {
        facts.notes.push(note(
            NoteKind::Coverage,
            if example_deployments == 1 {
                "1 deployment file under examples was not read.".to_owned()
            } else {
                format!("{example_deployments} deployment files under examples were not read.")
            },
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
