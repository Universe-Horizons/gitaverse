//! Port of `files/register.test.ts`: registration of the module's handlers with a
//! `CommandRegistry`.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

use std::sync::Arc;

use gitaverse_app_commands::{
    CancellationClass, CommandCategory, CommandDescriptor, CommandRegistry, IndexGuarantee,
    WorktreeGuarantee, undo_guarantee, undo_guarantee_gaps,
};
use gitaverse_app_files::{
    WorkingFileHandlerDeps, register_working_file_handlers, working_file_handlers,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::FileSystemPort;
use gitaverse_testing::InMemoryFileSystem;
use serde_json::json;

fn deps() -> WorkingFileHandlerDeps {
    WorkingFileHandlerDeps::new(Arc::new(InMemoryFileSystem::new()) as Arc<dyn FileSystemPort>)
}

#[test]
fn provides_exactly_the_file_write_handler() {
    let types: Vec<String> = working_file_handlers(&deps())
        .iter()
        .map(|h| h.command_type().to_owned())
        .collect();
    assert_eq!(types, vec!["file.write"]);
}

/// TS releases twice (the second call is a no-op); a Rust `Release` is consumed by `release`,
/// so the second call cannot be written.
#[test]
fn registers_and_releases() {
    let registry = CommandRegistry::new();
    let handle = register_working_file_handlers(&registry, &deps()).unwrap();
    assert_eq!(
        registry.list(),
        vec![CommandDescriptor {
            command_type: "file.write".to_owned(),
            category: CommandCategory::Local,
            undoable: true,
            cancellable: CancellationClass::QueuedOnly,
        }]
    );
    assert!(registry.get("file.write").is_some());
    handle.release();
    assert!(registry.get("file.write").is_none());
}

#[test]
fn file_write_has_its_undo_guarantee_row_backup_only_worktree() {
    // rust-coding-standards.md §13.4: the registered handler against the table.
    let registry = CommandRegistry::new();
    register_working_file_handlers(&registry, &deps())
        .unwrap()
        .detach();
    let gaps = undo_guarantee_gaps(&registry);
    assert!(gaps.is_empty(), "{gaps:?}");
    let g = undo_guarantee("file.write").unwrap();
    assert!(g.undoable);
    assert_eq!(g.index, IndexGuarantee::IfMergeable);
    assert_eq!(g.worktree, WorktreeGuarantee::BackupOnly);
}

#[test]
fn registering_twice_on_one_registry_is_a_defect() {
    let registry = CommandRegistry::new();
    let first = register_working_file_handlers(&registry, &deps()).unwrap();
    let e = register_working_file_handlers(&registry, &deps()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    // The failed second registration leaves the first one in place.
    assert!(registry.get("file.write").is_some());
    drop(first);
    assert!(registry.get("file.write").is_none());
}

#[test]
fn the_registered_handler_validates_stored_parameters_through_its_schema() {
    let registry = CommandRegistry::new();
    register_working_file_handlers(&registry, &deps())
        .unwrap()
        .detach();
    let handler = registry.get("file.write").unwrap();
    assert!(
        Arc::clone(&handler)
            .prepare(&json!({ "path": "../x", "content": "", "encoding": "utf-8", "eol": "lf" }))
            .is_err()
    );
    let prepared = handler
        .prepare(&json!({ "path": "x", "content": "", "encoding": "utf-8", "eol": "lf" }))
        .ok()
        .unwrap();
    assert_eq!(
        prepared.params(),
        &json!({ "path": "x", "content": "", "encoding": "utf-8", "eol": "lf", "bom": false, "stage": false })
    );
}

#[test]
fn a_detached_registration_stays_and_a_released_one_goes() {
    let registry = CommandRegistry::new();
    register_working_file_handlers(&registry, &deps())
        .unwrap()
        .detach();
    assert!(registry.get("file.write").is_some());
    let other = CommandRegistry::new();
    let handle = register_working_file_handlers(&other, &deps()).unwrap();
    assert!(handle.is_armed());
    drop(handle);
    assert!(other.get("file.write").is_none());
}
