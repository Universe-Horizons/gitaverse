//! Per-area change counters of one session (architecture.md §9.3). Port of
//! `session/generation-clock.ts`.

use std::sync::{Mutex, PoisonError};

use gitaverse_domain::{ChangeArea, Generations};

/// Monotonic counters, one per [`ChangeArea`]. Every refresh bumps the areas it saw change;
/// cached reads remember the generations they started at and are stored only when those areas
/// are unchanged at the end (compare-and-set, see `SessionCaches`).
///
/// Invariant: counters never decrease; [`current`](Self::current) returns a copy that later
/// bumps do not modify (TS: a frozen snapshot).
#[derive(Debug, Default)]
pub struct GenerationClock {
    counters: Mutex<Generations>,
}

impl GenerationClock {
    /// Every counter at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// The current counters.
    pub fn current(&self) -> Generations {
        *self.counters.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Increments each distinct area in `areas` by one (duplicates count once) and returns the
    /// new counters (unchanged when `areas` is empty).
    pub fn bump(&self, areas: &[ChangeArea]) -> Generations {
        let mut counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        let mut distinct: Vec<ChangeArea> = areas.to_vec();
        distinct.sort_unstable();
        distinct.dedup();
        for area in distinct {
            let counter = counters.get_mut(area);
            *counter = counter.saturating_add(1);
        }
        *counters
    }

    /// Whether any of `areas` moved since `seen` was taken (pass
    /// [`CHANGE_AREAS`](gitaverse_domain::CHANGE_AREAS) for every area, the TS default).
    pub fn changed_since(&self, seen: &Generations, areas: &[ChangeArea]) -> bool {
        let counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        areas.iter().any(|a| seen.get(*a) != counters.get(*a))
    }
}

#[cfg(test)]
mod tests {
    //! Port of `session/generation-clock.test.ts`.

    use gitaverse_domain::CHANGE_AREAS;

    use super::*;

    #[test]
    fn starts_at_zero_for_every_area() {
        assert_eq!(GenerationClock::new().current(), Generations::zero());
    }

    #[test]
    fn bumps_each_listed_area_once_duplicates_included() {
        let g = GenerationClock::new();
        let next = g.bump(&[ChangeArea::Refs, ChangeArea::Refs, ChangeArea::Head]);
        assert_eq!(
            next,
            Generations {
                refs: 1,
                head: 1,
                ..Generations::zero()
            }
        );
        assert_eq!(g.current(), next);
    }

    #[test]
    fn returns_frozen_snapshots_that_later_bumps_do_not_change() {
        let g = GenerationClock::new();
        let before = g.current();
        g.bump(&[ChangeArea::Index]);
        assert_eq!(before.index, 0);
        assert_eq!(g.current().index, 1);
    }

    #[test]
    fn an_empty_bump_returns_the_same_snapshot() {
        let g = GenerationClock::new();
        g.bump(&[ChangeArea::Stash]);
        let snap = g.current();
        assert_eq!(g.bump(&[]), snap);
    }

    #[test]
    fn changed_since_compares_only_the_requested_areas() {
        let g = GenerationClock::new();
        let seen = g.current();
        g.bump(&[ChangeArea::Worktree]);
        assert!(g.changed_since(&seen, &CHANGE_AREAS));
        assert!(g.changed_since(&seen, &[ChangeArea::Worktree]));
        assert!(!g.changed_since(&seen, &[ChangeArea::Refs, ChangeArea::Head]));
        assert!(!g.changed_since(&g.current(), &CHANGE_AREAS));
    }

    #[test]
    fn counters_are_monotonic_over_many_bumps_of_every_area() {
        let g = GenerationClock::new();
        for i in 1..=50_usize {
            let prev = g.current();
            let areas: Vec<ChangeArea> = CHANGE_AREAS
                .iter()
                .enumerate()
                .filter(|(j, _)| (i + j) % 3 == 0)
                .map(|(_, a)| *a)
                .collect();
            let next = g.bump(&areas);
            for a in CHANGE_AREAS {
                assert!(next.get(a) >= prev.get(a));
            }
        }
    }
}
