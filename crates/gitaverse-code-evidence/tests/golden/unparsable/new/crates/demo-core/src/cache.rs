/// A cache.
pub struct Cache {
    size: usize,
}

impl Cache {
    /// An empty cache.
    pub fn new(size: usize) -> Self {
        Self { size }
    }

    /// Makes room for `by` more entries, twice over.
    pub fn grow(&mut self, by: usize) {
        self.size += by * 2;
    }

    /// Makes room for one fewer entry.
    pub fn shrink(&mut self) {
        self.size -= 1;
    }
}

/// One more than `x` (an edit in progress: the parenthesis is not closed).
pub fn helper(x: usize) -> usize {
    (x + 1
}
