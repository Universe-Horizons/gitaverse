//! The real-file case of `askpass.test.ts` that runs the created script (a process, so it is an
//! integration test here). POSIX only, as in TS.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use gitaverse_adapter_credentials::{PASSPHRASE_VARIABLE, create_temp_askpass};
use gitaverse_ports::Platform;

#[test]
#[ignore = "real-git"]
fn creates_an_executable_private_script_that_prints_the_passphrase_and_is_removed_on_dispose() {
    let tmp = tempfile::tempdir().unwrap();
    let mut script = create_temp_askpass(tmp.path(), Platform::Linux).unwrap();
    let path = script.path().to_path_buf();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!fs::read_to_string(&path).unwrap().contains("secret"));
    let passphrase = "pa'ss \"wo$rd`\\!%*";
    let run = Command::new(&path)
        .arg("Enter passphrase:")
        .env_clear()
        .env(PASSPHRASE_VARIABLE, passphrase)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        format!("{passphrase}\n")
    );
    script.dispose();
    assert!(fs::metadata(&path).is_err());
    script.dispose();
}
