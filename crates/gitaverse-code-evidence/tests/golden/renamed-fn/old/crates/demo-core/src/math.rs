/// The sum of `items`.
pub fn compute_total(items: &[u32]) -> u32 {
    items.iter().sum()
}

/// Twice `x`.
pub fn double(x: u32) -> u32 {
    x * 2
}

/// A line about `items`.
pub fn report(items: &[u32]) -> String {
    format!("total {}", compute_total(items))
}
