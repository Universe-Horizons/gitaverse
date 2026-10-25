//! Integration (I): the golden recording driver against the git under test. Port of
//! `src/golden.int.test.ts`.
//!
//! Every corpus case builds its fixture scenario, runs the real git command (`FormatSpec`
//! formats included) and parses the output. When a corpus folder exists for this git version
//! the parsed output must equal its expected JSON; otherwise (a git version without a recorded
//! corpus yet) the output must still parse, chunk-invariantly.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::corpus::{
    Inputs, caps_for, folder_for, golden_cases, normalize_paths, read_expected, read_inputs,
};
use common::fixture::{Fixture, run_git};
use gitaverse_git_parsers::parse_git_version;
use gitaverse_test_support::git_env::IsolatedGitEnv;

#[test]
#[ignore = "real-git"]
fn golden_recording_driver_parses_the_output_of_the_git_under_test() {
    let env = IsolatedGitEnv::new();
    let root = env.root().to_path_buf();
    let version_run = run_git(&env, env.home(), &["--version"], None, &[]);
    let version = parse_git_version(&String::from_utf8_lossy(&version_run.stdout)).unwrap();
    let caps = caps_for(&version);
    let folder = folder_for(&version);
    let mut failures = Vec::new();
    let mut compared = 0;
    let cases = golden_cases();
    let total = cases.len();
    for c in cases {
        let label = format!("{}/{}", c.dir, c.name);
        let repo = (c.recipe)(Fixture::named(&env, &c.name)).build();
        let raw = (c.record)(&repo, &caps, &root);
        let inputs: Inputs = raw
            .into_iter()
            .map(|(k, v)| (k, normalize_paths(&v, &root)))
            .collect();
        let parsed = match (c.parse)(&inputs, &caps, None) {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!("{label}: {e:?}"));
                continue;
            }
        };
        if c.streaming {
            let bytes = inputs.get("stdout").cloned().unwrap_or_default();
            let chunks: Vec<&[u8]> = bytes.chunks(7).collect();
            match (c.parse)(&inputs, &caps, Some(&chunks)) {
                Ok(again) if again == parsed => {}
                other => failures.push(format!("{label}: 7-byte chunks gave {other:?}")),
            }
        }
        if read_inputs(c.dir, &folder, &c.name).is_some() {
            compared += 1;
            let expected = read_expected(c.dir, &folder, &c.name);
            if parsed != expected {
                failures.push(format!(
                    "{label} differs from {folder}\n--- expected\n{}\n+++ actual\n{}",
                    serde_json::to_string_pretty(&expected).unwrap(),
                    serde_json::to_string_pretty(&parsed).unwrap()
                ));
            }
        }
    }
    // A git version with a recorded corpus has every case recorded.
    assert!(
        compared == 0 || compared == total,
        "{compared} of {total} cases are recorded for {folder}"
    );
    assert!(
        failures.is_empty(),
        "{} of the golden cases failed against {} ({compared} compared with the corpus):\n{}",
        failures.len(),
        version.raw,
        failures.join("\n\n")
    );
}
