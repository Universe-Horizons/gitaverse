/// A cache.
pub struct Cache {
    size: usize,
}

impl Cache {
    /// An empty cache.
    pub fn new(size: usize) -> Self {
        Self { size }
    }

    /// Makes room for `by` more entries.
    pub fn grow(&mut self, by: usize) {
        self.size += by;
    }
}

/// One more than `x`.
pub fn helper(x: usize) -> usize {
    x + 1
}
