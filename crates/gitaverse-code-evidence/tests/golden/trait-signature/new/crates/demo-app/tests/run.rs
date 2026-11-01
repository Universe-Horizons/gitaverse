use demo_app::run::show;

#[test]
fn show_prints_a_record() {
    show(&FakeStore, 7);
}
