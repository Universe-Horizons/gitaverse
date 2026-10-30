//! Port of `env/node-env.test.ts`.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests (as in gitaverse-testing)"
)]

use super::*;

fn facts(platform: &str, env: &[(&str, Option<&str>)]) -> ProcessFacts {
    ProcessFacts {
        platform: platform.to_owned(),
        env: env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
            .collect(),
        home_dir: "/home/ana".to_owned(),
        tmp_dir: "/tmp".to_owned(),
        cpu_count: 8,
    }
}

fn win(env: &[(&str, Option<&str>)]) -> ProcessFacts {
    ProcessFacts {
        home_dir: r"C:\Users\Ana Ñ".to_owned(),
        tmp_dir: r"C:\Temp".to_owned(),
        ..facts("win32", env)
    }
}

fn app_data(f: ProcessFacts) -> PathBuf {
    OsEnv::from_facts("gitaverse", f)
        .unwrap()
        .app_data_dir()
        .to_path_buf()
}

#[test]
fn linux_xdg_config_home_when_absolute_dot_config_otherwise() {
    assert_eq!(
        app_data(facts("linux", &[])),
        Path::new("/home/ana/.config/gitaverse")
    );
    assert_eq!(
        app_data(facts("linux", &[("XDG_CONFIG_HOME", Some("/xdg/cfg"))])),
        Path::new("/xdg/cfg/gitaverse")
    );
    assert_eq!(
        app_data(facts("linux", &[("XDG_CONFIG_HOME", Some("relative/cfg"))])),
        Path::new("/home/ana/.config/gitaverse")
    );
    assert_eq!(
        app_data(facts("linux", &[("XDG_CONFIG_HOME", Some(""))])),
        Path::new("/home/ana/.config/gitaverse")
    );
}

#[test]
fn windows_appdata_in_any_case_or_the_roaming_profile() {
    assert_eq!(
        app_data(win(&[("AppData", Some(r"D:\Roam"))])),
        Path::new(r"D:\Roam\gitaverse")
    );
    assert_eq!(
        app_data(win(&[])),
        Path::new(r"C:\Users\Ana Ñ\AppData\Roaming\gitaverse")
    );
    assert_eq!(
        app_data(win(&[("APPDATA", Some("rel"))])),
        Path::new(r"C:\Users\Ana Ñ\AppData\Roaming\gitaverse")
    );
}

#[test]
fn macos_library_application_support() {
    let f = ProcessFacts {
        home_dir: "/Users/ana".to_owned(),
        ..facts("darwin", &[])
    };
    assert_eq!(
        app_data(f),
        Path::new("/Users/ana/Library/Application Support/gitaverse")
    );
}

#[test]
fn maps_other_posix_platforms_to_linux() {
    assert_eq!(to_platform("freebsd"), Platform::Linux);
    assert_eq!(to_platform("darwin"), Platform::Darwin);
    assert_eq!(to_platform("macos"), Platform::Darwin);
    assert_eq!(to_platform("win32"), Platform::Win32);
    assert_eq!(to_platform("windows"), Platform::Win32);
}

#[test]
fn get_is_case_insensitive_on_windows_only() {
    let w = OsEnv::from_facts(
        "a",
        ProcessFacts {
            env: vec![("Path".into(), Some(r"C:\bin".into()))],
            ..win(&[])
        },
    )
    .unwrap();
    assert_eq!(w.get("PATH").as_deref(), Some(r"C:\bin"));
    assert_eq!(w.get("path").as_deref(), Some(r"C:\bin"));
    let lin = OsEnv::from_facts("a", facts("linux", &[("Path", Some("/bin"))])).unwrap();
    assert_eq!(lin.get("PATH"), None);
    assert_eq!(lin.get("Path").as_deref(), Some("/bin"));
    assert_eq!(lin.get("toString"), None);
}

#[test]
fn inherited_drops_undefined_values_and_is_frozen() {
    // Frozen: the map is only reachable through `&`, so the type system keeps it read-only.
    let env = OsEnv::from_facts(
        "a",
        facts("linux", &[("A", Some("1")), ("B", None), ("C", Some(""))]),
    )
    .unwrap();
    let expected: BTreeMap<String, String> = [("A", "1"), ("C", "")]
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    assert_eq!(env.inherited(), &expected);
}

#[test]
fn path_separator_tmp_dir_home_and_cpu_count() {
    let lin = OsEnv::from_facts(
        "a",
        ProcessFacts {
            cpu_count: 0,
            ..facts("linux", &[])
        },
    )
    .unwrap();
    assert_eq!(lin.path_separator(), PathSeparator::Colon);
    assert_eq!(lin.cpu_count(), 1);
    assert_eq!(lin.tmp_dir(), Path::new("/tmp"));
    assert_eq!(lin.home_dir(), Path::new("/home/ana"));
    let w = OsEnv::from_facts(
        "a",
        ProcessFacts {
            cpu_count: 3,
            ..win(&[])
        },
    )
    .unwrap();
    assert_eq!(w.path_separator(), PathSeparator::Semicolon);
    assert_eq!(w.cpu_count(), 3);
    assert_eq!(w.platform(), Platform::Win32);
}

#[test]
fn rejects_application_names_that_are_not_a_single_safe_segment() {
    for bad in ["", "../x", "a/b", r"a\b", ".hidden"] {
        let e = OsEnv::from_facts(bad, facts("linux", &[])).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad:?}");
    }
}

#[test]
fn reads_the_live_process_by_default() {
    let env = OsEnv::new("gitaverse").unwrap();
    assert!(env.cpu_count() >= 1);
    assert!(!env.home_dir().as_os_str().is_empty());
    assert!(env.app_data_dir().ends_with("gitaverse"));
    assert!(env.get("PATH").or_else(|| env.get("Path")).is_some());
    assert_eq!(env.platform(), host_platform());
}

#[test]
fn children_never_see_the_desktops_relaunch_variables() {
    let env = |pairs: &[(&str, &str)]| -> Vec<(String, Option<String>)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect()
    };
    let names = |env: Vec<(String, Option<String>)>| -> Vec<String> {
        env.into_iter().map(|(k, _)| k).collect()
    };
    // The narrowed process: what it added goes, the rest stays.
    let narrowed = env(&[
        ("PATH", "/usr/bin"),
        ("GITAVERSE_REEXEC", "1"),
        ("VK_LOADER_DRIVERS_SELECT", "*nvidia*"),
        ("__EGL_VENDOR_LIBRARY_FILENAMES", "/nonexistent"),
        ("VK_LAYER_PATH", "/l"),
    ]);
    assert_eq!(
        names(without_relaunch_env(narrowed)),
        ["PATH", "VK_LAYER_PATH"]
    );
    // Without a narrowed relaunch the user's own driver variables are kept.
    let user = env(&[
        ("GITAVERSE_REEXEC", "fallback"),
        ("VK_LOADER_DRIVERS_SELECT", "*intel*"),
    ]);
    assert_eq!(
        names(without_relaunch_env(user)),
        ["VK_LOADER_DRIVERS_SELECT"]
    );
    let plain = env(&[("__EGL_VENDOR_LIBRARY_FILENAMES", "/e.json")]);
    assert_eq!(
        names(without_relaunch_env(plain)),
        ["__EGL_VENDOR_LIBRARY_FILENAMES"]
    );
    // The malloc arena cap goes only when the relaunch added it, in either relaunch.
    for reexec in ["1", "fallback"] {
        let added = env(&[
            ("GITAVERSE_REEXEC", reexec),
            ("GITAVERSE_REEXEC_MALLOC", "1"),
            ("MALLOC_ARENA_MAX", "2"),
            ("PATH", "/usr/bin"),
        ]);
        assert_eq!(names(without_relaunch_env(added)), ["PATH"]);
    }
    let users = env(&[("GITAVERSE_REEXEC", "1"), ("MALLOC_ARENA_MAX", "8")]);
    assert_eq!(names(without_relaunch_env(users)), ["MALLOC_ARENA_MAX"]);
}
