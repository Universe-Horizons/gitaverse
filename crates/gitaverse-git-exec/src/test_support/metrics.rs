//! `Metrics` that keeps every counter increment and histogram observation (port of
//! `@gitaverse/testing` `FakeMetrics`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gitaverse_kernel::{Counter, Histogram, Metrics, Tags};

use crate::exec::lock;

struct Series {
    name: String,
    tags: Vec<(String, String)>,
    count: AtomicU64,
    values: Mutex<Vec<f64>>,
}

impl Counter for Series {
    fn inc_by(&self, n: u64) {
        self.count.fetch_add(n, Ordering::SeqCst);
    }
}

impl Histogram for Series {
    fn observe(&self, value: f64) {
        lock(&self.values).push(value);
    }
}

#[derive(Default)]
pub(crate) struct FakeMetrics {
    counters: Mutex<Vec<Arc<Series>>>,
    histograms: Mutex<Vec<Arc<Series>>>,
}

fn sorted(tags: Tags<'_>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = tags
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    out.sort();
    out
}

fn series(list: &Mutex<Vec<Arc<Series>>>, name: &str, tags: Tags<'_>) -> Arc<Series> {
    let tags = sorted(tags);
    let mut list = lock(list);
    if let Some(s) = list.iter().find(|s| s.name == name && s.tags == tags) {
        return Arc::clone(s);
    }
    let s = Arc::new(Series {
        name: name.to_owned(),
        tags,
        count: AtomicU64::new(0),
        values: Mutex::new(Vec::new()),
    });
    list.push(Arc::clone(&s));
    s
}

fn matches(s: &Series, name: &str, wanted: Tags<'_>) -> bool {
    s.name == name
        && wanted
            .iter()
            .all(|(k, v)| s.tags.iter().any(|(sk, sv)| sk == k && sv == v))
}

impl FakeMetrics {
    pub(crate) fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Sum of the counter series of `name` that carry `tags`.
    pub(crate) fn counter_value(&self, name: &str, tags: Tags<'_>) -> u64 {
        lock(&self.counters)
            .iter()
            .filter(|s| matches(s, name, tags))
            .map(|s| s.count.load(Ordering::SeqCst))
            .sum()
    }

    /// Observations of the histogram series of `name` that carry `tags`.
    pub(crate) fn histogram_values(&self, name: &str, tags: Tags<'_>) -> Vec<f64> {
        lock(&self.histograms)
            .iter()
            .filter(|s| matches(s, name, tags))
            .flat_map(|s| lock(&s.values).clone())
            .collect()
    }
}

impl Metrics for FakeMetrics {
    fn counter(&self, name: &str, tags: Tags<'_>) -> Arc<dyn Counter> {
        series(&self.counters, name, tags)
    }

    fn histogram(&self, name: &str, tags: Tags<'_>) -> Arc<dyn Histogram> {
        series(&self.histograms, name, tags)
    }
}
