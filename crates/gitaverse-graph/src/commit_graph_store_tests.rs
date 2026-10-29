//! Port of `commit-graph-store.test.ts` and `commit-graph-store.prop.test.ts`.

use gitaverse_domain::{Identity, ObjectFormat, Oid};
use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;

use super::*;
use crate::UNLOADED_ROW;
use crate::test_fixtures::{
    DagOptions, StoreOf, TestCommit, arb_commit_dag, arb_dag_with_splits, batch_of,
    batch_of_format, commits_of, oid_bytes_for, oid_for, oid_for_format, store_of, store_of_with,
    synthetic_history,
};

const SHA1: ObjectFormat = ObjectFormat::Sha1;
const SHA256: ObjectFormat = ObjectFormat::Sha256;

fn merge() -> Vec<TestCommit> {
    commits_of(
        "
        m: c f
        f: e
        c: b
        e: b
        b: a
        a:
        ",
    )
}

fn store(format: ObjectFormat, initial_capacity: Option<usize>) -> CommitGraphStore {
    CommitGraphStore::new(CommitGraphStoreOptions {
        object_format: format,
        initial_capacity,
    })
}

fn parents(s: &CommitGraphStore, i: usize) -> Vec<u32> {
    s.parents_of(i).unwrap().to_vec()
}

fn range(from: usize, to: usize) -> RowRange {
    RowRange { from, to }
}

fn sorted(mut oids: Vec<Oid>) -> Vec<Oid> {
    oids.sort();
    oids
}

#[test]
fn stores_rows_in_batch_order_and_finds_them_by_hex_or_raw_oid() {
    let merge = merge();
    let s = store_of(&merge);
    assert_eq!(s.len(), 6);
    assert_eq!(s.object_format(), SHA1);
    for (i, c) in merge.iter().enumerate() {
        assert_eq!(s.oid_at(i).unwrap(), oid_for(&c.name));
        assert_eq!(s.index_of(&oid_for(&c.name)), Some(i));
        assert_eq!(s.index_of_bytes(&oid_bytes_for(&c.name, SHA1)), Some(i));
        assert_eq!(
            s.oid_bytes_at(i).unwrap(),
            &oid_bytes_for(&c.name, SHA1)[..]
        );
        assert_eq!(s.subject_at(i).unwrap(), c.name);
    }
    assert_eq!(s.index_of(&oid_for("missing")), None);
    assert_eq!(s.index_of(&oid_for_format("m", SHA256)), None);
    assert_eq!(s.index_of_bytes(&[0u8; 19]), None);
}

#[test]
fn links_parents_by_row_first_parent_first_and_flags_merges() {
    let s = store_of(&merge());
    assert_eq!(parents(&s, 0), [2, 1]);
    assert_eq!(parents(&s, 5), [0u32; 0]);
    assert!(s.is_merge_at(0).unwrap());
    assert!(!s.is_merge_at(1).unwrap());
    assert_eq!(s.parent_oid_at(0, 1).unwrap(), oid_for("f"));
    assert_eq!(s.pending_parents().len(), 0);
}

#[test]
fn works_with_sha256_object_ids() {
    let s = store_of_with(
        &merge(),
        &StoreOf {
            format: Some(SHA256),
            ..StoreOf::default()
        },
    );
    assert_eq!(s.oid_at(0).unwrap().as_str().len(), 64);
    assert_eq!(s.index_of(&oid_for_format("e", SHA256)), Some(3));
    assert_eq!(parents(&s, 0), [2, 1]);
}

#[test]
fn marks_parents_that_are_not_loaded_and_resolves_them_on_a_later_append() {
    let merge = merge();
    let mut s = store(SHA1, Some(2));
    let first = s.append(&batch_of(&merge[..3])).unwrap();
    assert_eq!(first, range(0, 3));
    assert_eq!(parents(&s, 0), [2, 1]);
    assert_eq!(parents(&s, 1), [UNLOADED_ROW]);
    assert_eq!(parents(&s, 2), [UNLOADED_ROW]);
    assert_eq!(s.parent_oid_at(1, 0).unwrap(), oid_for("e"));
    assert_eq!(s.parent_oid_at(2, 0).unwrap(), oid_for("b"));
    assert_eq!(
        sorted(s.pending_parents()),
        sorted(vec![oid_for("b"), oid_for("e")])
    );
    let second = s.append(&batch_of(&merge[3..])).unwrap();
    assert_eq!(second, range(3, 6));
    assert_eq!(parents(&s, 1), [3]);
    assert_eq!(parents(&s, 2), [4]);
    assert_eq!(s.pending_parents().len(), 0);
}

#[test]
fn groups_slots_waiting_for_the_same_parent() {
    let mut s = store_of(&commits_of("x: p\ny: p\nz: q p"));
    assert_eq!(s.pending_parents(), [oid_for("p"), oid_for("q")]);
    s.append(&batch_of(&commits_of("p:"))).unwrap();
    assert_eq!(parents(&s, 0), [3]);
    assert_eq!(parents(&s, 1), [3]);
    assert_eq!(parents(&s, 2), [UNLOADED_ROW, 3]);
    assert_eq!(s.pending_parents(), [oid_for("q")]);
}

#[test]
fn resolves_pending_parents_on_prepend_and_shifts_every_row() {
    let merge = merge();
    // Older part first (c's parent b loads with it), then the newest commits on top.
    let mut s = store_of(&merge[2..]);
    assert_eq!(parents(&s, 0), [2]);
    let r = s.prepend(&batch_of(&merge[..2])).unwrap();
    assert_eq!(r, range(0, 2));
    assert_eq!(s.len(), 6);
    assert_eq!(s.index_of(&oid_for("c")), Some(2));
    assert_eq!(parents(&s, 0), [2, 1]);
    assert_eq!(parents(&s, 1), [3]);
    assert_eq!(parents(&s, 2), [4]);
    assert_eq!(s.subject_at(0).unwrap(), "m");
    assert_eq!(s.subject_at(5).unwrap(), "a");
}

#[test]
fn keeps_pending_slots_of_old_rows_valid_across_a_prepend() {
    let mut s = store_of(&commits_of("c: b\nb: a"));
    s.prepend(&batch_of(&commits_of("n: c"))).unwrap();
    assert_eq!(parents(&s, 2), [UNLOADED_ROW]);
    assert_eq!(s.parent_oid_at(2, 0).unwrap(), oid_for("a"));
    s.append(&batch_of(&commits_of("a:"))).unwrap();
    assert_eq!(parents(&s, 2), [3]);
}

#[test]
fn prepend_can_load_parents_that_rows_below_were_waiting_for() {
    let mut s = store_of(&commits_of("x: p"));
    s.prepend(&batch_of(&commits_of("p:"))).unwrap();
    assert_eq!(s.oid_at(0).unwrap(), oid_for("p"));
    // The parent now sits above its child: still linked (the layout ignores such lines).
    assert_eq!(parents(&s, 1), [0]);
    assert_eq!(s.pending_parents().len(), 0);
}

#[test]
fn skips_commits_that_are_already_loaded_overlapping_pages_and_duplicates() {
    let merge = merge();
    let mut s = store_of(&merge[..4]);
    let mut overlap = merge[2..5].to_vec();
    overlap.push(merge[4].clone());
    assert_eq!(s.append(&batch_of(&overlap)).unwrap(), range(4, 5));
    assert_eq!(s.len(), 5);
    assert_eq!(s.prepend(&batch_of(&merge[..2])).unwrap(), range(0, 0));
    assert_eq!(s.append(&batch_of(&[])).unwrap(), range(5, 5));
}

#[test]
fn prepends_a_very_large_batch() {
    let n = 150_000;
    let commits: Vec<TestCommit> = (0..n)
        .map(|i| {
            let parent = if i + 1 < n {
                format!("p{}", i + 1)
            } else {
                "base".to_owned()
            };
            TestCommit::new(format!("p{i}"), &[parent.as_str()])
        })
        .collect();
    let mut s = store_of(&commits_of("base:"));
    assert_eq!(s.prepend(&batch_of(&commits)).unwrap(), range(0, n));
    assert_eq!(s.len(), n + 1);
    assert_eq!(s.subject_at(n).unwrap(), "base");
    assert_eq!(parents(&s, n - 1), [u32::try_from(n).unwrap()]);
}

#[test]
fn accepts_count_long_parent_offsets() {
    let mut b = batch_of(&commits_of("x: y z\ny:"));
    b.parent_offsets.truncate(b.count);
    let mut s = store(SHA1, None);
    s.append(&b).unwrap();
    assert_eq!(parents(&s, 0), [1, UNLOADED_ROW]);
    assert_eq!(parents(&s, 1), [0u32; 0]);
    // The last commit's parents run to the end of `parent_oids`.
    let mut b = batch_of(&commits_of("x: y\ny: z"));
    b.parent_offsets.truncate(b.count);
    let mut s = store(SHA1, None);
    s.append(&b).unwrap();
    assert_eq!(parents(&s, 1), [UNLOADED_ROW]);
    assert_eq!(s.parent_oid_at(1, 0).unwrap(), oid_for("z"));
}

type Patch = Box<dyn Fn(&mut ColumnarBatch)>;

#[test]
fn rejects_malformed_batches_as_defects() {
    let good = batch_of(&merge());
    let mut s = store(SHA1, None);
    let patches: Vec<Patch> = vec![
        Box::new(|b| b.object_format = SHA256),
        Box::new(|b| b.oids = vec![0; 10]),
        Box::new(|b| b.parent_offsets = vec![0, 1]),
        Box::new(|b| b.parent_offsets = vec![0, 2, 1, 3, 4, 5, 6]),
        Box::new(|b| b.parent_offsets = vec![0, 2, 3, 4, 5, 6, 99]),
        Box::new(|b| b.parent_oids = vec![0; 21]),
        Box::new(|b| b.subjects = Vec::new()),
        Box::new(|b| b.is_merge = Vec::new()),
        Box::new(|b| b.author_times = Vec::new()),
        Box::new(|b| b.author_names = Vec::new()),
        Box::new(|b| b.author_emails = Vec::new()),
    ];
    for patch in &patches {
        let mut bad = good.clone();
        patch(&mut bad);
        let e = s.append(&bad).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Internal);
    }
    let mut wrong = good.clone();
    wrong.object_format = SHA256;
    assert!(s.prepend(&wrong).is_err());
    assert_eq!(s.len(), 0);
    // Bytes past `count` ids are ignored.
    let mut longer = good.clone();
    longer.oids.extend([0; 20]);
    assert_eq!(s.append(&longer).unwrap(), range(0, 6));
    let mut s = store(SHA1, None);
    // An empty batch may have empty offsets.
    let mut empty = batch_of(&[]);
    empty.parent_offsets.clear();
    assert_eq!(s.append(&empty).unwrap(), range(0, 0));
}

#[test]
fn treats_out_of_range_rows_and_slots_as_defects() {
    let s = store_of(&merge());
    let e = s.oid_at(6).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    assert!(e.cause().unwrap().message.contains("out of range"));
    assert!(s.parents_of(usize::MAX).is_err());
    assert!(s.time_at(6).is_err());
    assert!(s.author_at(6).is_err());
    assert!(s.subject_at(6).is_err());
    assert!(s.is_merge_at(6).is_err());
    assert!(s.oid_bytes_at(6).is_err());
    let e = s.parent_oid_at(0, 2).unwrap_err();
    assert!(e.cause().unwrap().message.contains("no parent slot"));
    assert!(s.parent_oid_at(0, usize::MAX).is_err());
}

#[test]
fn stores_times_as_clamped_unsigned_seconds() {
    let times = [1_700_000_000, -5, 1_i64 << 40, i64::MIN];
    let commits: Vec<TestCommit> = commits_of("a: b\nb: c\nc: d\nd:")
        .into_iter()
        .zip(times)
        .map(|(mut c, t)| {
            c.time = Some(t);
            c
        })
        .collect();
    let s = store_of(&commits);
    let got: Vec<u32> = (0..4).map(|i| s.time_at(i).unwrap()).collect();
    assert_eq!(got, [1_700_000_000, 0, u32::MAX, 0]);
}

#[test]
fn interns_authors_and_keeps_unicode_subjects_intact() {
    let mut a = TestCommit::new("a", &["b"]).by("Zoë", "z@x");
    a.subject = Some("修正: emoji 🎉".into());
    let mut b = TestCommit::new("b", &[]).by("Zoë", "z@x");
    b.subject = Some("line\twith tab".into());
    let c = TestCommit::new("c", &[]).by("Zoë", "other@x");
    let s = store_of(&[a, b, c]);
    assert_eq!(s.author_at(0).unwrap(), s.author_at(1).unwrap());
    assert_ne!(s.author_at(2).unwrap(), s.author_at(0).unwrap());
    assert_eq!(
        s.authors().get(s.author_at(0).unwrap()).unwrap(),
        &Identity::new("Zoë", "z@x")
    );
    assert_eq!(s.authors().len(), 2);
    assert_eq!(s.subject_at(0).unwrap(), "修正: emoji 🎉");
    assert_eq!(s.subject_at(1).unwrap(), "line\twith tab");
}

#[test]
fn widens_author_ids_past_65_536_distinct_authors() {
    let n = 70_000usize;
    let commits: Vec<TestCommit> = (0..n)
        .map(|i| TestCommit::new(format!("c{i}"), &[]).by(&format!("A{i}"), &format!("{i}@x")))
        .collect();
    let mut s = store(SHA1, Some(10));
    s.append(&batch_of(&commits[..1000])).unwrap();
    s.append(&batch_of(&commits[1000..])).unwrap();
    assert_eq!(s.authors().len(), n);
    assert_eq!(s.author_at(n - 1).unwrap(), u32::try_from(n - 1).unwrap());
    assert_eq!(
        s.authors().get(s.author_at(65_536).unwrap()).unwrap(),
        &Identity::new("A65536", "65536@x")
    );
    assert_eq!(s.author_at(3).unwrap(), 3);
    // Wide author ids take 4 bytes per row.
    assert_eq!(
        s.bytes(),
        s.capacity * (20 + 4 + 4 + 4 + 1)
            + 4
            + s.parents.len() * 4
            + s.index.bytes()
            + s.pending_index.bytes()
    );
    // prepend after widening keeps the wide column
    s.prepend(&batch_of(
        &[TestCommit::new("top", &["c0"]).by("A3", "3@x")],
    ))
    .unwrap();
    assert_eq!(s.author_at(0).unwrap(), 3);
    assert_eq!(s.author_at(n).unwrap(), u32::try_from(n - 1).unwrap());
}

#[test]
fn grows_past_its_initial_capacity_and_accounts_for_its_bytes() {
    let mut s = store(SHA1, Some(1));
    let before = s.bytes();
    s.append(&batch_of(&merge())).unwrap();
    assert_eq!(s.len(), 6);
    assert!(s.bytes() > before);
    assert_eq!(parents(&s, 0), [2, 1]);
    let defaults = store(SHA256, None);
    assert!(defaults.bytes() > 1024 * 32);
    assert_eq!(defaults.len(), 0);
}

#[test]
fn grows_its_columns_by_half_and_accounts_for_every_column_in_its_bytes() {
    let bytes_of = |s: &CommitGraphStore| {
        // oids, parent_start, parents, times, author ids (u16), flags, indexes.
        s.capacity * 20
            + (s.capacity + 1) * 4
            + s.parents.len() * 4
            + s.capacity * 4
            + s.capacity * 2
            + s.capacity
            + s.index.bytes()
            + s.pending_index.bytes()
    };
    let mut s = store(SHA1, Some(4));
    // Room for 4 rows and ceil(4 * 1.125) = 5 parents.
    assert_eq!((s.capacity, s.parents.len()), (4, 5));
    assert_eq!(s.bytes(), bytes_of(&s));
    // 5 parents fit exactly; 5 rows grow the row columns to 4 * 1.5 = 6.
    s.append(&batch_of(&commits_of("a: b c\nb: c\nc: d\nd: e\ne:")))
        .unwrap();
    assert_eq!((s.capacity, s.parents.len()), (6, 5));
    assert_eq!(s.bytes(), bytes_of(&s));
    // One more parent grows the parents column to 5 * 1.5 = 8.
    s.append(&batch_of(&commits_of("f: a"))).unwrap();
    assert_eq!((s.capacity, s.parents.len()), (6, 8));
    assert_eq!(s.bytes(), bytes_of(&s));
    assert_eq!(parents(&s, 5), [0]);
}

#[test]
fn compacts_the_pending_table_once_at_most_half_of_64_groups_wait() {
    let kids: Vec<TestCommit> = (0..64)
        .map(|i| TestCommit::new(format!("k{i}"), &[format!("p{i}").as_str()]))
        .collect();
    let mut s = store_of(&kids);
    let roots = |range: std::ops::Range<usize>| -> Vec<TestCommit> {
        range
            .map(|i| TestCommit::new(format!("p{i}"), &[]))
            .collect()
    };
    // 33 of 64 still waiting: more than half, kept as is.
    s.append(&batch_of(&roots(0..31))).unwrap();
    assert_eq!(s.pending_parents().len(), 33);
    assert_eq!(s.pending_groups.len(), 64);
    // 32 of 64: rebuilt with only the live groups.
    s.append(&batch_of(&roots(31..32))).unwrap();
    assert_eq!(s.pending_groups.len(), 32);
    assert_eq!(s.pending_parents().len(), 32);
    s.append(&batch_of(&roots(32..64))).unwrap();
    assert_eq!(s.pending_parents().len(), 0);
    assert_eq!(parents(&s, 63), [u32::try_from(s.len() - 1).unwrap()]);
}

#[test]
fn compacts_the_pending_table_after_many_resolutions() {
    // 200 roots each waiting for its own parent; then load 150 of those parents.
    let kids: Vec<TestCommit> = (0..200)
        .map(|i| TestCommit::new(format!("k{i}"), &[format!("p{i}").as_str()]))
        .collect();
    let mut s = store_of(&kids);
    assert_eq!(s.pending_parents().len(), 200);
    let roots: Vec<TestCommit> = (0..150)
        .map(|i| TestCommit::new(format!("p{i}"), &[]))
        .collect();
    s.append(&batch_of(&roots)).unwrap();
    assert_eq!(s.pending_parents().len(), 50);
    assert_eq!(s.pending_groups.len(), 50);
    assert_eq!(s.parent_oid_at(199, 0).unwrap(), oid_for("p199"));
    s.append(&batch_of(&[TestCommit::new("p199", &[])]))
        .unwrap();
    assert_eq!(
        parents(&s, 199),
        [u32::try_from(s.index_of(&oid_for("p199")).unwrap()).unwrap()]
    );
    assert_eq!(s.pending_parents().len(), 49);
    // pending slots stay correct across a prepend after compaction
    s.prepend(&batch_of(&[TestCommit::new("top", &["k0"])]))
        .unwrap();
    assert_eq!(s.parent_oid_at(151, 0).unwrap(), oid_for("p150"));
    assert_eq!(s.index_of_bytes(&oid_for("top").to_bytes()), Some(0));
}

// ---- properties (commit-graph-store.prop.test.ts) ----

fn raw_batch(oids: &[Vec<u8>], format: ObjectFormat) -> ColumnarBatch {
    let n = oids.len();
    ColumnarBatch {
        count: n,
        object_format: format,
        oids: oids.concat(),
        parent_offsets: vec![0; n + 1],
        parent_oids: Vec::new(),
        author_times: vec![0; n],
        author_names: vec!["a".into(); n],
        author_emails: vec!["e".into(); n],
        subjects: vec!["s".into(); n],
        is_merge: vec![false; n],
    }
}

fn distinct_oids(len: usize) -> impl Strategy<Value = Vec<Vec<u8>>> {
    prop::collection::hash_set(prop::collection::vec(any::<u8>(), len), 0..=300)
        .prop_map(|set| set.into_iter().collect())
}

fn round_trip(format: ObjectFormat, oids: &[Vec<u8>], cut: usize) -> Result<(), TestCaseError> {
    let mut s = store(format, Some(1 + cut % 7));
    let k = if oids.is_empty() { 0 } else { cut % oids.len() };
    s.append(&raw_batch(&oids[..k], format)).unwrap();
    s.append(&raw_batch(&oids[k..], format)).unwrap();
    prop_assert_eq!(s.len(), oids.len());
    for (i, o) in oids.iter().enumerate() {
        let hex = Oid::from_bytes(o).unwrap();
        prop_assert_eq!(s.index_of_bytes(o), Some(i));
        prop_assert_eq!(s.index_of(&hex), Some(i));
        prop_assert_eq!(s.oid_at(i).unwrap(), hex);
    }
    Ok(())
}

proptest! {
    #[test]
    fn append_index_of_round_trip_sha1(oids in distinct_oids(20), cut in any::<usize>()) {
        round_trip(SHA1, &oids, cut)?;
    }

    #[test]
    fn append_index_of_round_trip_sha256(oids in distinct_oids(32), cut in any::<usize>()) {
        round_trip(SHA256, &oids, cut)?;
    }

    #[test]
    fn splitting_the_walk_into_pages_does_not_change_the_store(
        (commits, splits) in arb_dag_with_splits(DagOptions {
            octopus: true,
            criss_cross: true,
            ..DagOptions::new(60)
        })
    ) {
        let one = store_of(&commits);
        let paged = store_of_with(&commits, &StoreOf {
            splits,
            initial_capacity: Some(2),
            ..StoreOf::default()
        });
        prop_assert_eq!(paged.len(), one.len());
        for r in 0..one.len() {
            prop_assert_eq!(paged.oid_at(r).unwrap(), one.oid_at(r).unwrap());
            prop_assert_eq!(paged.parents_of(r).unwrap(), one.parents_of(r).unwrap());
            prop_assert!(!one.parents_of(r).unwrap().contains(&UNLOADED_ROW));
        }
        prop_assert_eq!(paged.pending_parents().len(), 0);
    }

    #[test]
    fn store_bytes_per_row_at_most_48_sized_to_the_walk(
        commits in arb_commit_dag(DagOptions::new(200))
    ) {
        let s = store_of_with(&commits, &StoreOf {
            initial_capacity: Some(commits.len()),
            ..StoreOf::default()
        });
        // A fixed allowance covers the minimum table sizes of tiny stores.
        prop_assert!(s.bytes() <= 48 * s.len() + 1024);
    }
}

#[test]
fn store_bytes_per_row_at_most_48_on_a_100k_commit_history() {
    let commits = synthetic_history(100_000, 42, 12);
    let s = store_of_with(
        &commits,
        &StoreOf {
            initial_capacity: Some(commits.len()),
            splits: vec![2000, 50_000],
            ..StoreOf::default()
        },
    );
    assert_eq!(s.len(), 100_000);
    assert!(s.bytes() <= 48 * s.len(), "{} bytes", s.bytes());
}

#[test]
fn batch_helpers_build_consistent_batches() {
    let b = batch_of_format(&merge(), SHA256);
    assert_eq!(b.oid_len(), 32);
    assert_eq!(b.oids.len(), 6 * 32);
    assert_eq!(ColumnarBatch::empty(SHA1).parent_offsets, [0]);
    assert_eq!(RowRange { from: 1, to: 3 }.as_range(), 1..3);
    assert_eq!(
        CommitGraphStoreOptions::new(SHA1),
        CommitGraphStoreOptions {
            object_format: SHA1,
            initial_capacity: None
        }
    );
}
