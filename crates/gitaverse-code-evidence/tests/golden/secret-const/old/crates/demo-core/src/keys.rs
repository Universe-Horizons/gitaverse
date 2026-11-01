//! Keys (fixture of the analysis prompt's secret scan: the constant is outside every hunk).

pub const KEY: &str = "sk-ant-fixture-key-not-real-000000000000000000";
    /// How long the key is, plus a margin.
    ///
    /// The margin leaves room for a separator.
    pub fn key_len() -> usize {
        let base = KEY.len();
        base + 1
    }
