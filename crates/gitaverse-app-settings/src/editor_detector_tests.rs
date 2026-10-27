//! Port of `settings/editor-detector.test.ts`.

use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_kernel::ErrorCode;
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};
use serde_json::json;

use super::*;
use crate::test_support::{HookedFs, cancelled, code, env_for, fs_for, o, run};
use Platform::{Darwin, Linux, Win32};

struct Setup {
    fs: Arc<InMemoryFileSystem>,
    detector: EditorDetector,
}

fn setup(platform: Platform, files: &[&str], vars: &[(&str, &str)]) -> Setup {
    let fs = fs_for(platform, files);
    let env = env_for(platform, vars);
    let detector = EditorDetector::new(Arc::clone(&fs) as Arc<dyn FileSystemPort>, env);
    Setup { fs, detector }
}

fn detect(d: &EditorDetector) -> Vec<DetectedEditor> {
    run(d.detect(&o())).expect("detect failed")
}

fn ids(d: &EditorDetector) -> Vec<String> {
    detect(d).into_iter().map(|e| e.id).collect()
}

fn triples(found: &[DetectedEditor]) -> Vec<(&str, &str, EditorSource)> {
    found
        .iter()
        .map(|e| (e.id.as_str(), e.executable.as_str(), e.source))
        .collect()
}

mod linux {
    use super::*;

    #[test]
    fn finds_editors_on_path_in_preset_order_once_each() {
        let t = setup(
            Linux,
            &[
                "/usr/local/bin/subl",
                "/usr/bin/code",
                "/usr/local/bin/code",
                "/opt/x/zed",
            ],
            &[("PATH", "/usr/local/bin:/usr/bin:/opt/x")],
        );
        let found = detect(&t.detector);
        assert_eq!(
            triples(&found),
            vec![
                ("vscode", "/usr/local/bin/code", EditorSource::Path),
                ("sublime", "/usr/local/bin/subl", EditorSource::Path),
                ("zed", "/opt/x/zed", EditorSource::Path),
            ]
        );
        assert_eq!(found[0].name, "Visual Studio Code");
        assert_eq!(found[0].args, ["--goto", "{file}:{line}"]);
    }

    #[test]
    fn path_hits_are_preferred_over_known_locations() {
        let t = setup(
            Linux,
            &["/home/test/bin/code", "/snap/bin/code"],
            &[("PATH", "/home/test/bin")],
        );
        let first = detect(&t.detector).remove(0);
        assert_eq!(first.executable, "/home/test/bin/code");
        assert_eq!(first.source, EditorSource::Path);
    }

    #[test]
    fn falls_back_to_known_locations_when_not_on_path() {
        let t = setup(
            Linux,
            &["/snap/bin/code", "/home/test/.local/bin/zed"],
            &[("PATH", "/nonexistent")],
        );
        assert_eq!(
            triples(&detect(&t.detector)),
            vec![
                ("vscode", "/snap/bin/code", EditorSource::KnownLocation),
                (
                    "zed",
                    "/home/test/.local/bin/zed",
                    EditorSource::KnownLocation
                ),
            ]
        );
    }

    #[test]
    fn ignores_directories_and_unreadable_path_entries_handles_an_unset_path() {
        let t = setup(Linux, &["/usr/bin/other"], &[]);
        t.fs.seed_dir("/usr/bin/code");
        assert!(detect(&t.detector).is_empty());
        let t2 = setup(Linux, &[], &[("PATH", "::/does/not/exist::")]);
        assert!(detect(&t2.detector).is_empty());
    }

    #[test]
    fn does_not_offer_editors_for_other_platforms() {
        let t = setup(
            Linux,
            &["/usr/local/bin/mate", "/usr/bin/notepad++.exe"],
            &[("PATH", "/usr/local/bin:/usr/bin")],
        );
        assert!(detect(&t.detector).is_empty());
    }

    #[test]
    fn finds_linux_only_editors() {
        let t = setup(
            Linux,
            &["/usr/bin/kate", "/usr/bin/gedit"],
            &[("PATH", "/usr/bin")],
        );
        assert_eq!(ids(&t.detector), ["kate", "gedit"]);
    }
}

mod mac_os {
    use super::*;

    #[test]
    fn finds_the_app_bundle_binary_and_homebrew_links() {
        let t = setup(
            Darwin,
            &[
                "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
                "/opt/homebrew/bin/mate",
                "/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl",
            ],
            &[("PATH", "/usr/bin")],
        );
        let found = detect(&t.detector);
        assert_eq!(
            found.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["vscode", "sublime", "textmate"]
        );
        assert!(
            found
                .iter()
                .all(|e| e.source == EditorSource::KnownLocation)
        );
    }

    #[test]
    fn prefers_path() {
        let t = setup(
            Darwin,
            &["/usr/local/bin/code", "/opt/homebrew/bin/code"],
            &[("PATH", "/opt/homebrew/bin:/usr/local/bin")],
        );
        assert_eq!(detect(&t.detector)[0].executable, "/opt/homebrew/bin/code");
    }
}

mod windows {
    use super::*;

    #[test]
    fn searches_path_with_pathext_case_insensitively_with_quoted_entries() {
        let t = setup(
            Win32,
            &[
                "C:\\Tools\\code.EXE",
                "C:\\Program Files\\Sub Lime\\subl.exe",
            ],
            &[
                (
                    "Path",
                    "C:\\Windows;\"C:\\Program Files\\Sub Lime\";C:\\Tools",
                ),
                ("PATHEXT", ".COM;.EXE;.BAT;.CMD"),
            ],
        );
        let found: Vec<(String, String)> = detect(&t.detector)
            .into_iter()
            .map(|e| (e.id, e.executable.to_lowercase()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("vscode".to_owned(), "c:\\tools\\code.exe".to_owned()),
                (
                    "sublime".to_owned(),
                    "c:\\program files\\sub lime\\subl.exe".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn never_offers_batch_files_cmd_bat_even_when_pathext_lists_them() {
        let t = setup(
            Win32,
            &[
                "C:\\Tools\\code.cmd",
                "C:\\Tools\\codium.bat",
                "C:\\Users\\test\\AppData\\Local\\Programs\\Microsoft VS Code\\bin\\code.cmd",
            ],
            &[
                ("PATH", "C:\\Tools"),
                ("PATHEXT", ".CMD;.BAT"),
                ("LOCALAPPDATA", "C:\\Users\\test\\AppData\\Local"),
            ],
        );
        assert!(detect(&t.detector).is_empty());
    }

    #[test]
    fn uses_default_extensions_when_pathext_is_missing() {
        let t = setup(Win32, &["C:\\T\\codium.exe"], &[("PATH", "C:\\T")]);
        assert_eq!(ids(&t.detector), ["vscodium"]);
    }

    #[test]
    fn checks_absolute_install_locations_from_the_templates_and_expands_environment_variables() {
        let t = setup(
            Win32,
            &[
                "C:\\Program Files\\Notepad++\\notepad++.exe",
                "C:\\Users\\test\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe",
                "C:\\Program Files\\Sublime Text\\subl.exe",
            ],
            &[
                ("PATH", "C:\\Windows"),
                ("LOCALAPPDATA", "C:\\Users\\test\\AppData\\Local"),
                ("ProgramFiles", "C:\\Program Files"),
            ],
        );
        assert_eq!(ids(&t.detector), ["vscode", "sublime", "notepad-plus-plus"]);
    }

    #[test]
    fn skips_known_locations_whose_variables_are_not_set() {
        let t = setup(
            Win32,
            &["C:\\Users\\test\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe"],
            &[("PATH", "C:\\Windows")],
        );
        assert!(detect(&t.detector).is_empty());
    }

    #[test]
    fn does_not_treat_a_mac_os_path_as_present() {
        let t = setup(Win32, &[], &[("PATH", "C:\\Windows")]);
        assert!(detect(&t.detector).is_empty());
    }
}

mod robustness {
    use super::*;

    #[test]
    fn is_cancellable() {
        let t = setup(Linux, &["/usr/bin/code"], &[("PATH", "/usr/bin")]);
        assert_eq!(
            code(run(t.detector.detect(&cancelled()))),
            ErrorCode::Cancelled
        );
    }

    #[test]
    fn can_be_cancelled_while_scanning_path() {
        let path = (0..50)
            .map(|i| format!("/d{i}"))
            .collect::<Vec<_>>()
            .join(":");
        let fs = Arc::new(HookedFs::new(fs_for(Linux, &[])));
        let env = env_for(Linux, &[("PATH", &path)]);
        let opts = o();
        let token = opts.cancel.clone();
        let calls = AtomicUsize::new(0);
        fs.set_before_stat(move |_| {
            if calls.fetch_add(1, Ordering::SeqCst) + 1 == 5 {
                token.cancel();
            }
        });
        let detector = EditorDetector::new(fs, env);
        assert_eq!(code(run(detector.detect(&opts))), ErrorCode::Cancelled);
    }

    #[test]
    fn treats_file_system_errors_as_not_installed_there() {
        let t = setup(Linux, &["/usr/bin/code"], &[("PATH", "/usr/bin")]);
        t.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
        assert!(ids(&t.detector).contains(&"vscode".to_owned()));
    }

    #[test]
    fn handles_a_huge_path() {
        let dirs = (0..2000).map(|i| format!("/bin{i}")).collect::<Vec<_>>();
        let t = setup(Linux, &["/bin1999/zed"], &[("PATH", &dirs.join(":"))]);
        assert_eq!(ids(&t.detector), ["zed"]);
    }
}

mod rust_only {
    use super::*;

    #[test]
    fn detected_editors_serialise_as_in_ts() {
        let t = setup(Linux, &["/snap/bin/code"], &[]);
        assert_eq!(
            serde_json::to_value(detect(&t.detector)).unwrap(),
            json!([{
                "id": "vscode",
                "name": "Visual Studio Code",
                "executable": "/snap/bin/code",
                "args": ["--goto", "{file}:{line}"],
                "source": "known-location"
            }])
        );
    }

    #[test]
    fn expands_home_and_variables_as_the_ts_regexes() {
        let t = setup(
            Win32,
            &[],
            &[("A", "x"), ("EMPTY", ""), ("PATH", "C:\\Windows")],
        );
        let d = &t.detector;
        assert_eq!(
            d.expand("~/bin/zed").as_deref(),
            Some("C:\\Users\\test/bin/zed")
        );
        assert_eq!(d.expand("~x").as_deref(), Some("~x"));
        assert_eq!(d.expand("%%A%").as_deref(), Some("%x"));
        // As the TS regex: `% of %` reads as a variable named " of ", which is unset.
        assert_eq!(d.expand("50% of %A%"), None);
        assert_eq!(d.expand("a%").as_deref(), Some("a%"));
        assert_eq!(d.expand("%EMPTY%\\x"), None);
        assert_eq!(d.expand("%MISSING%\\x"), None);
        assert!(format!("{d:?}").contains("EditorDetector"));
    }
}
