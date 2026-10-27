//! The syslibs shim: `ldconfig -p` parsing, `.pc` text and the command.

use super::*;

const LDCONFIG: &str = "\
1234 libs found in cache `/etc/ld.so.cache'
\tlibxkbcommon.so.0 (libc6,x86-64) => /lib/x86_64-linux-gnu/libxkbcommon.so.0
\tlibxkbcommon.so.0 (libc6,AArch64) => /lib/aarch64-linux-gnu/libxkbcommon.so.0
\tlibxkbcommon-x11.so.0 (libc6,x86-64) => /lib/x86_64-linux-gnu/libxkbcommon-x11.so.0
\tlibxkbcommon.so (libc6,x86-64) => /usr/lib/x86_64-linux-gnu/libxkbcommon.so
";

#[test]
fn finds_the_runtime_library_of_this_architecture_by_soname() {
    let found = find_in_ldconfig(LDCONFIG, "xkbcommon").unwrap();
    let expected = if cfg!(target_arch = "aarch64") {
        "/lib/aarch64-linux-gnu/libxkbcommon.so.0"
    } else {
        "/lib/x86_64-linux-gnu/libxkbcommon.so.0"
    };
    if cfg!(any(target_arch = "aarch64", target_arch = "x86_64")) {
        assert_eq!(found, PathBuf::from(expected));
    }
}

#[test]
fn a_link_name_does_not_match_a_longer_one() {
    // `xkbcommon` must not pick `libxkbcommon-x11.so.0`, and an unversioned `.so` is no soname.
    let only_x11 = "\tlibxkbcommon-x11.so.0 (libc6,x86-64) => /l/libxkbcommon-x11.so.0\n\
                    \tlibxkbcommon.so (libc6,x86-64) => /l/libxkbcommon.so\n";
    assert_eq!(find_in_ldconfig(only_x11, "xkbcommon"), None);
    assert_eq!(find_in_ldconfig("", "xkbcommon"), None);
}

#[test]
fn the_pc_file_links_the_shim_directory() {
    let text = pc_file(&LIBS[1], Path::new("/repo/target/syslibs/lib"));
    assert!(text.contains("libdir=/repo/target/syslibs/lib\n"));
    assert!(text.contains("Name: xkbcommon-x11\n"));
    assert!(text.contains("Libs: -L${libdir} -lxkbcommon-x11\n"));
    assert!(text.contains(APT_PACKAGES));
}

#[test]
fn the_shim_lives_under_target() {
    assert_eq!(
        shim_dir(Path::new("/repo")),
        PathBuf::from("/repo/target/syslibs")
    );
}

#[test]
fn every_required_library_is_an_xkbcommon_library() {
    let required: Vec<&str> = LIBS
        .iter()
        .filter(|l| l.required)
        .map(|l| l.module)
        .collect();
    assert_eq!(required, vec!["xkbcommon", "xkbcommon-x11"]);
}

#[test]
fn unknown_options_are_usage_errors() {
    let mut args = Args::new(vec!["--nope".to_owned()]);
    let mut out = Vec::new();
    let err = command(&mut args, Path::new("/nonexistent"), &mut out).unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidArgument);
}

#[cfg(target_os = "linux")]
#[test]
fn ensure_is_idempotent_in_a_temporary_directory() {
    let dir = tempfile::tempdir().unwrap();
    let first = ensure(dir.path()).unwrap();
    let second = ensure(dir.path()).unwrap();
    assert_eq!(first, second);
    assert!(dir.path().join(STAMP).is_file());
    for (lib, outcome) in &first {
        if let Outcome::Shimmed(runtime) = outcome {
            let link = dir.path().join("lib").join(format!("lib{}.so", lib.link));
            assert_eq!(&std::fs::read_link(&link).unwrap(), runtime);
            let pc = dir
                .path()
                .join("pkgconfig")
                .join(format!("{}.pc", lib.module));
            assert!(std::fs::read_to_string(pc).unwrap().contains(lib.link));
        }
    }
}
