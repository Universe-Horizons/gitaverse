//! Metrics interface (counters and histograms); exporters live in adapters and `doctor`. Port
//! of `packages/kernel/src/metrics.ts`.

use std::sync::{Arc, LazyLock};

/// Low-cardinality dimension values, as `(name, value)` pairs.
pub type Tags<'a> = &'a [(&'a str, &'a str)];

/// A monotonically increasing count.
pub trait Counter: Send + Sync {
    /// Adds `n`.
    fn inc_by(&self, n: u64);

    /// Adds 1.
    fn inc(&self) {
        self.inc_by(1);
    }
}

/// A distribution of observed values (durations in ms, sizes in bytes).
pub trait Histogram: Send + Sync {
    /// Records one value.
    fn observe(&self, value: f64);
}

/// Factory of instruments; implementations cache instruments by name and tags.
pub trait Metrics: Send + Sync {
    /// The counter `name` with `tags`.
    fn counter(&self, name: &str, tags: Tags<'_>) -> Arc<dyn Counter>;

    /// The histogram `name` with `tags`.
    fn histogram(&self, name: &str, tags: Tags<'_>) -> Arc<dyn Histogram>;
}

struct NoopInstrument;

impl Counter for NoopInstrument {
    fn inc_by(&self, _n: u64) {}
}

impl Histogram for NoopInstrument {
    fn observe(&self, _value: f64) {}
}

static NOOP_COUNTER: LazyLock<Arc<dyn Counter>> = LazyLock::new(|| Arc::new(NoopInstrument));
static NOOP_HISTOGRAM: LazyLock<Arc<dyn Histogram>> = LazyLock::new(|| Arc::new(NoopInstrument));

/// Null-object [`Metrics`]: every instrument discards its input (and the same instrument is
/// returned for every name).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopMetrics;

impl Metrics for NoopMetrics {
    fn counter(&self, _name: &str, _tags: Tags<'_>) -> Arc<dyn Counter> {
        Arc::clone(&NOOP_COUNTER)
    }

    fn histogram(&self, _name: &str, _tags: Tags<'_>) -> Arc<dyn Histogram> {
        Arc::clone(&NOOP_HISTOGRAM)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_inert_instruments() {
        let metrics = NoopMetrics;
        let c = metrics.counter("spawns", &[("repo", "r")]);
        let h = metrics.histogram("lock.hold.ms", &[]);
        c.inc();
        c.inc_by(5);
        h.observe(1.5);
        assert!(Arc::ptr_eq(&metrics.counter("other", &[]), &c));
        let as_dyn: &dyn Metrics = &metrics;
        assert!(Arc::ptr_eq(&as_dyn.histogram("x", &[]), &h));
    }

    #[test]
    fn inc_adds_one() {
        struct Count(std::sync::atomic::AtomicU64);
        impl Counter for Count {
            fn inc_by(&self, n: u64) {
                self.0.fetch_add(n, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let c = Count(std::sync::atomic::AtomicU64::new(0));
        c.inc();
        c.inc_by(2);
        assert_eq!(c.0.load(std::sync::atomic::Ordering::SeqCst), 3);
    }
}
