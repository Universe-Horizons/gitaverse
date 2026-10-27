//! Port of `settings/tool-presets.test.ts`.

use std::collections::HashSet;

use super::*;
use crate::command_template::{LaunchCommandBuilder, LaunchContext, parse_command_template};
use crate::errors::{is_lower_alnum, is_lower_alnum_dash, matches_id};
use crate::model::TOOL_KINDS;

const PLATFORMS: [Platform; 3] = [Linux, Darwin, Win32];

fn ids(list: &[&ToolPreset]) -> Vec<&'static str> {
    list.iter().map(|p| p.id).collect()
}

#[test]
fn every_template_parses_and_uses_only_known_placeholders() {
    for p in &TOOL_PRESETS {
        for (platform, templates) in p.commands {
            assert!(!templates.is_empty(), "{:?}/{}/{platform:?}", p.kind, p.id);
            for t in *templates {
                assert!(
                    parse_command_template(t).is_ok(),
                    "{}/{platform:?}: {t}",
                    p.id
                );
            }
        }
    }
}

#[test]
fn ids_are_unique_per_kind_and_well_formed() {
    let mut seen = HashSet::new();
    for p in &TOOL_PRESETS {
        assert!(
            matches_id(p.id, is_lower_alnum, is_lower_alnum_dash, 40),
            "{}",
            p.id
        );
        assert!(seen.insert((p.kind, p.id)), "{}", p.id);
    }
}

#[test]
fn diff_and_merge_presets_cover_the_tools_of_f036_and_f097() {
    let diff = ids(&presets_for(Diff, Linux));
    for id in [
        "beyond-compare",
        "p4merge",
        "kdiff3",
        "meld",
        "vscode",
        "araxis",
    ] {
        assert!(diff.contains(&id), "{id}");
    }
    assert!(ids(&presets_for(Diff, Darwin)).contains(&"kaleidoscope"));
    assert!(!ids(&presets_for(Diff, Linux)).contains(&"kaleidoscope"));
    let merge = ids(&presets_for(Merge, Win32));
    for id in [
        "beyond-compare",
        "p4merge",
        "kdiff3",
        "meld",
        "vscode",
        "araxis",
    ] {
        assert!(merge.contains(&id), "{id}");
    }
}

#[test]
fn merge_templates_use_all_of_local_remote_base_and_merged() {
    for p in presets_for(Merge, Linux) {
        let t = p.commands_for(Linux).first().copied().unwrap_or("");
        for ph in ["{local}", "{remote}", "{base}", "{merged}"] {
            assert!(t.contains(ph), "{}: {ph}", p.id);
        }
    }
}

#[test]
fn diff_templates_need_only_local_and_remote_editors_only_file_and_line() {
    let ctx = LaunchContext {
        local: Some("/l".into()),
        remote: Some("/r".into()),
        file: Some("/f".into()),
        line: Some(3),
        repo: Some("/repo".into()),
        ..LaunchContext::default()
    };
    for kind in [Diff, Editor, Terminal, FileManager] {
        for p in presets_for(kind, Linux) {
            for t in p.commands_for(Linux) {
                let built = LaunchCommandBuilder::new()
                    .template(t)
                    .context(ctx.clone())
                    .build();
                assert!(built.is_ok(), "{kind:?}/{}: {t}", p.id);
            }
        }
    }
}

#[test]
fn every_kind_has_presets_on_every_platform() {
    for platform in PLATFORMS {
        for kind in TOOL_KINDS {
            assert!(
                !presets_for(kind, platform).is_empty(),
                "{kind:?}/{platform:?}"
            );
        }
    }
}

#[test]
fn find_preset_and_default_preset_id() {
    assert_eq!(
        find_preset(Editor, "vscode").map(|p| p.name),
        Some("Visual Studio Code")
    );
    assert!(find_preset(Editor, "meld").is_none());
    assert_eq!(default_preset_id(Terminal), Some("default-terminal"));
    assert_eq!(default_preset_id(FileManager), Some("default-file-manager"));
    assert_eq!(default_preset_id(Editor), None);
    assert_eq!(default_preset_id(Diff), None);
}

#[test]
fn windows_templates_quote_programs_with_spaces() {
    for p in &TOOL_PRESETS {
        for t in p.commands_for(Win32) {
            if t.contains("Program Files") {
                assert!(t.starts_with('"'), "{t}");
            }
        }
    }
}
