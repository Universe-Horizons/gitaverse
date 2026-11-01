use demo_core::store::{Options, Store};

/// Prints record `id`.
pub fn show(store: &dyn Store, id: u64) {
    let opts = Options { fresh: false, limit: 10 };
    if let Some(v) = store.load(id, &opts) {
        println!("{v}");
    }
}
