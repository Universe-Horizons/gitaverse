macro_rules! getter {
    ($name:ident, $ty:ty) => {
        #[must_use]
        pub fn $name(&self) -> $ty {
            self.$name
        }
    };
}

/// A point.
pub struct Point {
    x: i32,
    y: i32,
    z: i32,
}

impl Point {
    getter!(x, i32);
    getter!(y, i32);
    getter!(z, i32);
}

thread_local! {
    static COUNTER: std::cell::Cell<u32> = std::cell::Cell::new(0);
}

/// Bumps the counter.
pub fn bump() -> u32 {
    COUNTER.with(|c| {
        c.set(c.get() + 2);
        c.get()
    })
}
