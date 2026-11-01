use demo_core::store::Store;

/// Prints record `id`.
pub fn show(store: &dyn Store, id: u32) {
    if let Some(v) = store.load(id) {
        println!("{v}");
    }
}
