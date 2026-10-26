//! Port of `golden/golden.test.ts` and `golden/chunked-variants.test.ts`.

use std::collections::BTreeSet;

use proptest::prelude::*;
use serde::Serialize;
use serde_json::json;

use super::*;

fn panic_text(f: impl FnOnce()) -> String {
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_err();
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

fn tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("golden test ")
        .tempdir()
        .unwrap()
}

#[derive(Serialize)]
struct Entries<'a> {
    entries: Vec<Entry<'a>>,
}

#[derive(Serialize)]
struct Entry<'a> {
    path: &'a str,
}

// --- golden helpers ---------------------------------------------------------------------------

#[test]
fn records_input_and_expectation_with_golden_record_then_verifies_them() {
    let dir = tempdir();
    let mut opts = GoldenOptions::new(dir.path()).with_version("2.43.0");
    opts.record = true;
    let bytes = record_golden("status/basic", || vec![1, 0, 255], &opts);
    assert_eq!(bytes, [1, 0, 255]);
    let actual = Entries {
        entries: vec![Entry { path: "a b" }],
    };
    verify_golden("status/basic", &actual, &opts);
    let paths = golden_paths("status/basic", &opts);
    assert_eq!(
        paths.input,
        dir.path()
            .join("git-2.43.0")
            .join("status")
            .join("basic.input")
    );
    assert_eq!(
        fs::read_to_string(&paths.expected).unwrap(),
        "{\n  \"entries\": [\n    {\n      \"path\": \"a b\"\n    }\n  ]\n}\n"
    );

    opts.record = false;
    let mut produced = false;
    let replay = record_golden(
        "status/basic",
        || {
            produced = true;
            Vec::new()
        },
        &opts,
    );
    assert!(!produced);
    assert_eq!(replay, [1, 0, 255]);
    verify_golden("status/basic", &actual, &opts);
    let changed = Entries {
        entries: vec![Entry { path: "changed" }],
    };
    let text = panic_text(|| verify_golden("status/basic", &changed, &opts));
    assert!(text.contains("golden status/basic"), "{text}");
}

#[test]
fn verifies_against_the_newest_version_folder_by_default_numeric_order() {
    let dir = tempdir();
    for v in ["2.9.0", "2.43.0", "2.39.1"] {
        let folder = dir.path().join(format!("git-{v}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("x.expected.json"),
            json!({ "v": v }).to_string(),
        )
        .unwrap();
    }
    let opts = GoldenOptions::new(dir.path());
    verify_golden("x", &json!({ "v": "2.43.0" }), &opts);
    assert_eq!(
        golden_paths("x", &opts).expected,
        dir.path().join("git-2.43.0").join("x.expected.json")
    );
}

#[test]
fn gitaverse_golden_git_version_selects_the_folder() {
    let dir = tempdir();
    let mut opts = GoldenOptions::new(dir.path());
    opts.env_git_version = Some("2.39.0".to_owned());
    assert_eq!(
        golden_paths("x", &opts).input,
        dir.path().join("git-2.39.0").join("x.input")
    );
}

#[test]
#[ignore = "real-git"]
fn records_into_the_version_of_the_git_under_test_when_none_is_given() {
    let dir = tempdir();
    let mut opts = GoldenOptions::new(dir.path());
    opts.record = true;
    if let Some(git) = std::env::var_os("GITAVERSE_TEST_GIT") {
        opts.git = git;
    }
    record_golden("probe", || vec![1], &opts);
    let input = golden_paths("probe", &opts).input;
    let folder = input
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy();
    let version = folder.strip_prefix("git-").unwrap();
    assert_eq!(version.split('.').count(), 3, "{folder}");
    assert!(
        version.split('.').all(|p| p.parse::<u32>().is_ok()),
        "{folder}"
    );
    assert!(input.ends_with("probe.input"));
}

#[test]
fn fails_clearly_when_the_corpus_or_a_file_is_missing() {
    let dir = tempdir();
    let opts = GoldenOptions::new(dir.path());
    assert!(
        panic_text(|| {
            record_golden("nope", Vec::new, &opts);
        })
        .contains("no golden corpus")
    );
    fs::create_dir_all(dir.path().join("git-2.43.0")).unwrap();
    let text = panic_text(|| {
        record_golden("nope", Vec::new, &opts);
    });
    assert!(
        text.contains("golden input") && text.contains("is missing"),
        "{text}"
    );
    let text = panic_text(|| verify_golden("nope", &json!({}), &opts));
    assert!(
        text.contains("golden expectation") && text.contains("is missing"),
        "{text}"
    );
}

#[test]
fn rejects_unsafe_names() {
    let dir = tempdir();
    let opts = GoldenOptions::new(dir.path()).with_version("1");
    for bad in ["../x", "a/../b", "/abs", "sp ace", "", "a//b", "a\\b"] {
        assert!(
            panic_text(|| {
                golden_paths(bad, &opts);
            })
            .contains("invalid golden name"),
            "{bad}"
        );
    }
    golden_paths("ok/name-1.v2", &opts);
}

// --- toGoldenJson -----------------------------------------------------------------------------

#[test]
fn renders_bytes_as_utf8_text_or_hex() {
    assert_eq!(
        to_golden_json(&GoldenBytes("héllo".as_bytes())),
        json!({ "$utf8": "héllo" })
    );
    assert_eq!(
        to_golden_json(&GoldenBytes(&[0xff, 0x00])),
        json!({ "$hex": "ff00" })
    );
    // TS `DataView`: any byte view renders the same way.
    assert_eq!(
        to_golden_json(&GoldenBytes(&[1, 2][..])),
        json!({ "$utf8": "\u{1}\u{2}" })
    );
}

#[test]
fn renders_other_typed_arrays_maps_sets_bigints_and_special_numbers() {
    assert_eq!(
        to_golden_json(&GoldenTyped {
            kind: "Uint32Array",
            values: &[1u32, 2]
        }),
        json!({ "$typed": "Uint32Array", "values": [1, 2] })
    );
    assert_eq!(
        to_golden_json(&GoldenTyped {
            kind: "BigInt64Array",
            values: &[GoldenBigInt(3)]
        }),
        json!({ "$typed": "BigInt64Array", "values": [{ "$bigint": "3" }] })
    );
    let set = GoldenSet(&[1]);
    assert_eq!(
        to_golden_json(&GoldenMap(&[("k", set)])),
        json!({ "$map": [["k", { "$set": [1] }]] })
    );
    assert_eq!(
        to_golden_json(&GoldenNumber(f64::NAN)),
        json!({ "$number": "NaN" })
    );
    assert_eq!(
        to_golden_json(&GoldenNumber(f64::INFINITY)),
        json!({ "$number": "Infinity" })
    );
    assert_eq!(to_golden_json(&GoldenNumber(1.5)), json!(1.5));
}

#[test]
fn drops_undefined_fields_and_nulls_undefined_array_items_like_json() {
    #[derive(Serialize)]
    struct Record {
        #[serde(skip_serializing_if = "Option::is_none")]
        a: Option<i32>,
        b: Vec<Option<i32>>,
    }
    assert_eq!(
        to_golden_json(&Record {
            a: None,
            b: vec![None, Some(1)]
        }),
        json!({ "b": [null, 1] })
    );
    assert_eq!(to_golden_json(&None::<i32>), Value::Null);
    assert_eq!(to_golden_json("s"), json!("s"));
    assert_eq!(to_golden_json(&true), json!(true));
}

// --- chunkedVariants --------------------------------------------------------------------------

fn all(bytes: &[u8]) -> Vec<Vec<Vec<u8>>> {
    chunked_variants(bytes, DEFAULT_CHUNK_SEED)
}

fn shape(variants: &[Vec<Vec<u8>>]) -> Vec<Vec<usize>> {
    variants
        .iter()
        .map(|v| v.iter().map(Vec::len).collect())
        .collect()
}

#[test]
fn starts_with_the_whole_input_then_one_byte_per_chunk() {
    let v = all(b"abcd");
    assert_eq!(v[0], [b"abcd".to_vec()]);
    assert_eq!(shape(&v)[1], [1, 1, 1, 1]);
}

#[test]
fn covers_every_two_chunk_split_of_small_inputs() {
    let splits: BTreeSet<usize> = all(b"abcdef")
        .iter()
        .filter(|v| v.len() == 2 && v.iter().all(|c| !c.is_empty()))
        .map(|v| v[0].len())
        .collect();
    assert_eq!(splits, BTreeSet::from([1, 2, 3, 4, 5]));
}

#[test]
fn includes_empty_chunks_around_and_inside_the_input() {
    let v = all(b"xyz");
    assert!(
        v.iter()
            .any(|c| c.len() == 3 && c[0].is_empty() && c[2].is_empty())
    );
    assert!(v.iter().any(|c| c.len() == 3 && c[1].is_empty()));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    #[test]
    fn every_variant_concatenates_back_to_the_input_property(
        bytes in proptest::collection::vec(any::<u8>(), 0..700),
        seed in any::<u32>(),
    ) {
        for v in chunked_variants(&bytes, seed) {
            prop_assert_eq!(v.concat(), bytes.clone());
        }
    }
}

#[test]
fn random_variants_depend_on_the_seed_and_are_deterministic() {
    let bytes: Vec<u8> = (0..300).map(|i| u8::try_from(i & 0xff).unwrap()).collect();
    let of = |seed| shape(&chunked_variants(&bytes, seed));
    assert_eq!(of(1), of(1));
    assert_ne!(of(1), of(2));
    assert_eq!(of(DEFAULT_CHUNK_SEED), shape(&all(&bytes)));
}

#[test]
fn includes_random_chunkings_with_sizes_other_than_the_fixed_ones() {
    let bytes = vec![0u8; 200];
    let sizes: BTreeSet<usize> = shape(&all(&bytes)).into_iter().flatten().collect();
    assert!(sizes.contains(&0));
    assert!(sizes.iter().any(|s| ![0, 1, 2, 3, 7, 64, 200].contains(s)));
}

#[test]
fn samples_split_points_for_large_inputs_instead_of_enumerating_them() {
    let bytes = vec![0u8; 100_000];
    let v = all(&bytes);
    assert!(v.len() < 200);
    assert!(v.iter().all(|c| c.concat().len() == bytes.len()));
}

#[test]
fn handles_empty_and_one_byte_inputs() {
    let empty = all(&[]);
    assert!(empty.contains(&Vec::new()));
    assert!(empty.iter().all(|v| v.concat().is_empty()));
    let one = all(&[7]);
    assert!(one.iter().all(|v| v.concat() == [7]));
}

#[test]
fn chunks_are_copies_of_the_input() {
    let bytes = b"abc".to_vec();
    let mut first = all(&bytes).remove(0);
    first[0].fill(0);
    assert_eq!(bytes, b"abc");
}

#[test]
fn mulberry32_yields_values_in_0_1() {
    let mut r = Mulberry32::new(42);
    for _ in 0..1000 {
        let x = r.next_f64();
        assert!((0.0..1.0).contains(&x));
    }
}

#[test]
fn mulberry32_matches_the_typescript_sequence() {
    // Rust-only: the first values of `mulberry32(42)` as JavaScript computes them, so seeded
    // chunkings are the same in both suites.
    let mut r = Mulberry32::new(42);
    let first: Vec<u64> = (0..3)
        .map(|_| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "values are in [0, 2^32)"
            )]
            let n = (r.next_f64() * 4_294_967_296.0) as u64;
            n
        })
        .collect();
    assert_eq!(first, [2_581_720_956, 1_925_393_290, 3_661_312_704]);
}
