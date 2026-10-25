//! Compare-and-set cache for one value versioned by per-area generations
//! (architecture.md §9.3). Port of `packages/kernel/src/single-value-cache.ts`.

use std::collections::{BTreeMap, BTreeSet};

/// Per-area generation counters, e.g. `{ refs: 3, head: 7 }`. The kernel cannot see domain's
/// `ChangeArea`, so the area type is a parameter (a string by default).
pub type GenerationVector<A = String> = BTreeMap<A, u64>;

/// A cached value and the generations it was read at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedValue<T, A = String> {
    /// The value.
    pub value: T,
    /// The generations at which it was read.
    pub generations: GenerationVector<A>,
}

/// Holds at most one value together with the generations it was read at.
///
/// Reads record the generations at start (`seen`) and store their result with
/// [`set_if_unchanged`](Self::set_if_unchanged)`(value, seen, current)` at the end, so a read
/// that raced with a change, or that is older than the cached value, never overwrites fresher
/// data.
#[derive(Debug, Clone)]
pub struct SingleValueCache<T, A = String> {
    areas: Option<Vec<A>>,
    entry: Option<CachedValue<T, A>>,
}

impl<T, A: Ord + Clone> Default for SingleValueCache<T, A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, A: Ord + Clone> SingleValueCache<T, A> {
    /// An empty cache comparing every area present in either vector.
    pub fn new() -> Self {
        Self {
            areas: None,
            entry: None,
        }
    }

    /// An empty cache comparing only `areas` (the areas the value depends on); changes in other
    /// areas never reject a write.
    pub fn with_areas(areas: &[A]) -> Self {
        Self {
            areas: Some(areas.to_vec()),
            entry: None,
        }
    }

    /// The cached value and the generations it was read at, or `None` when empty.
    pub fn get(&self) -> Option<&CachedValue<T, A>> {
        self.entry.as_ref()
    }

    /// Stores `value` read at `seen` if the compared areas are unchanged in `current` and the
    /// cached entry (if any) is not newer than `seen`. Returns `true` when stored, `false` when
    /// the read was stale and the value was discarded.
    pub fn set_if_unchanged(
        &mut self,
        value: T,
        seen: GenerationVector<A>,
        current: &GenerationVector<A>,
    ) -> bool {
        let areas: Vec<A> = match &self.areas {
            Some(areas) => areas.clone(),
            None => seen
                .keys()
                .chain(current.keys())
                .cloned()
                .collect::<BTreeSet<A>>()
                .into_iter()
                .collect(),
        };
        if areas.iter().any(|a| seen.get(a) != current.get(a)) {
            return false;
        }
        if let Some(existing) = &self.entry {
            let newer = areas.iter().any(|a| {
                matches!(
                    (existing.generations.get(a), seen.get(a)),
                    (Some(had), Some(now)) if had > now
                )
            });
            if newer {
                return false;
            }
        }
        self.entry = Some(CachedValue {
            value,
            generations: seen,
        });
        true
    }

    /// Drops the cached value.
    pub fn invalidate(&mut self) {
        self.entry = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn g(entries: &[(&str, u64)]) -> GenerationVector {
        entries.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    }

    #[test]
    fn starts_empty_and_stores_a_value_read_at_unchanged_generations() {
        let mut cache = SingleValueCache::new();
        assert!(cache.get().is_none());
        let gens = g(&[("refs", 1), ("head", 2)]);
        assert!(cache.set_if_unchanged("v1", gens.clone(), &gens));
        assert_eq!(
            cache.get(),
            Some(&CachedValue {
                value: "v1",
                generations: gens
            })
        );
    }

    #[test]
    fn rejects_a_read_that_raced_with_a_change_in_a_compared_area() {
        let mut cache = SingleValueCache::new();
        assert!(!cache.set_if_unchanged(
            "stale",
            g(&[("refs", 1), ("head", 1)]),
            &g(&[("refs", 2), ("head", 1)])
        ));
        assert!(cache.get().is_none());
    }

    #[test]
    fn treats_an_area_present_on_only_one_side_as_changed() {
        let mut cache = SingleValueCache::new();
        assert!(!cache.set_if_unchanged("x", g(&[("refs", 1)]), &g(&[("refs", 1), ("head", 0)])));
        assert!(!cache.set_if_unchanged("x", g(&[("refs", 1), ("head", 0)]), &g(&[("refs", 1)])));
    }

    #[test]
    fn compares_only_the_configured_areas() {
        let mut cache = SingleValueCache::with_areas(&["refs".to_owned()]);
        assert!(cache.set_if_unchanged(
            "v",
            g(&[("refs", 3), ("worktree", 1)]),
            &g(&[("refs", 3), ("worktree", 9)])
        ));
        assert!(!cache.set_if_unchanged(
            "w",
            g(&[("refs", 3), ("worktree", 1)]),
            &g(&[("refs", 4), ("worktree", 1)])
        ));
        assert_eq!(cache.get().unwrap().value, "v");
    }

    #[test]
    fn never_lets_an_older_read_overwrite_a_fresher_cached_value() {
        let mut cache = SingleValueCache::new();
        assert!(cache.set_if_unchanged("new", g(&[("refs", 5)]), &g(&[("refs", 5)])));
        assert!(!cache.set_if_unchanged("old", g(&[("refs", 4)]), &g(&[("refs", 4)])));
        assert_eq!(cache.get().unwrap().value, "new");
        assert!(cache.set_if_unchanged("same-gen", g(&[("refs", 5)]), &g(&[("refs", 5)])));
        assert_eq!(cache.get().unwrap().value, "same-gen");
        assert!(cache.set_if_unchanged("newer", g(&[("refs", 6)]), &g(&[("refs", 6)])));
    }

    #[test]
    fn ignores_areas_missing_from_the_cached_entry_when_checking_freshness() {
        let mut cache = SingleValueCache::with_areas(&["refs".to_owned(), "head".to_owned()]);
        assert!(cache.set_if_unchanged("a", g(&[("refs", 5)]), &g(&[("refs", 5)])));
        assert!(cache.set_if_unchanged(
            "b",
            g(&[("refs", 5), ("head", 1)]),
            &g(&[("refs", 5), ("head", 1)])
        ));
    }

    #[test]
    fn invalidate_empties_the_cache() {
        let mut cache = SingleValueCache::new();
        cache.set_if_unchanged(1, g(&[("a", 1)]), &g(&[("a", 1)]));
        cache.invalidate();
        assert!(cache.get().is_none());
        assert!(cache.set_if_unchanged(0, g(&[("a", 0)]), &g(&[("a", 0)])));
    }

    #[test]
    fn does_not_alias_the_areas_option() {
        let mut areas = vec!["refs".to_owned()];
        let mut cache = SingleValueCache::with_areas(&areas);
        areas.push("head".to_owned());
        assert!(cache.set_if_unchanged(
            "v",
            g(&[("refs", 1), ("head", 1)]),
            &g(&[("refs", 1), ("head", 2)])
        ));
    }

    #[test]
    fn accepts_typed_areas() {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Area {
            Refs,
            Head,
        }
        let mut cache: SingleValueCache<&str, Area> = SingleValueCache::with_areas(&[Area::Refs]);
        let seen: GenerationVector<Area> = [(Area::Refs, 1), (Area::Head, 1)].into();
        let current: GenerationVector<Area> = [(Area::Refs, 1), (Area::Head, 2)].into();
        assert!(cache.set_if_unchanged("v", seen, &current));
    }

    const AREAS: [&str; 3] = ["refs", "head", "index"];

    /// Model: a generation clock bumped at random; concurrent reads start (recording `seen`) and
    /// finish (calling `set_if_unchanged` with the clock's current value) in random order.
    #[derive(Debug, Clone)]
    enum Step {
        Bump(usize),
        Start,
        Finish(usize),
    }

    fn arb_step() -> impl Strategy<Value = Step> {
        prop_oneof![
            (0usize..3).prop_map(Step::Bump),
            Just(Step::Start),
            (0usize..=10).prop_map(Step::Finish),
        ]
    }

    proptest! {
        #[test]
        fn set_if_unchanged_rejects_every_stale_write_the_cache_never_regresses(
            steps in prop::collection::vec(arb_step(), 0..=80),
        ) {
            let mut cache: SingleValueCache<GenerationVector> = SingleValueCache::new();
            let mut clock: GenerationVector = AREAS.iter().map(|a| ((*a).to_owned(), 0)).collect();
            let mut in_flight: Vec<GenerationVector> = Vec::new();
            for step in steps {
                match step {
                    Step::Bump(area) => {
                        *clock.get_mut(AREAS[area]).unwrap() += 1;
                    }
                    Step::Start => in_flight.push(clock.clone()),
                    Step::Finish(read) => {
                        if in_flight.is_empty() {
                            continue;
                        }
                        let seen = in_flight.remove(read % in_flight.len());
                        let before = cache.get().cloned();
                        let stored = cache.set_if_unchanged(seen.clone(), seen.clone(), &clock);
                        let fresh = AREAS.iter().all(|a| seen[*a] == clock[*a]);
                        let older = before
                            .as_ref()
                            .is_some_and(|b| AREAS.iter().any(|a| b.generations[*a] > seen[*a]));
                        prop_assert_eq!(stored, fresh && !older);
                        let after = cache.get().cloned();
                        if stored {
                            prop_assert_eq!(after.as_ref().map(|e| &e.value), Some(&seen));
                        } else {
                            prop_assert_eq!(&after, &before);
                        }
                        if let (Some(before), Some(after)) = (&before, &after) {
                            for a in AREAS {
                                prop_assert!(after.generations[a] >= before.generations[a]);
                            }
                        }
                    }
                }
            }
        }
    }
}
