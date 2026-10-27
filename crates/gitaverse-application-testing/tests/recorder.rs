//! Port of `recorder.test.ts`: `RecordedEvents`, `record_engine` and `subscribe_all`.

#![allow(
    clippy::unwrap_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use std::sync::{Arc, Mutex};

use gitaverse_application_testing::{
    RecordedEvents, Recorder, make_sequence, record_engine, subscribe_all,
};
use gitaverse_domain::{ObjectFormat, StatusEntry, UntrackedMode};
use gitaverse_kernel::{CallOptions, EventBus};
use gitaverse_ports::{GitEngine, NoopDisposer, StatusOptions};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, files};

#[test]
fn recorded_events_keep_order_and_number_events_from_the_shared_sequence() {
    let next = make_sequence();
    let e = RecordedEvents::new(next.clone());
    e.record("a", 1);
    next.next();
    e.record("b", 2);
    e.record("a", 3);
    assert_eq!(e.types(), ["a", "b", "a"]);
    assert_eq!(e.all().iter().map(|x| x.seq).collect::<Vec<_>>(), [0, 2, 3]);
    assert_eq!(e.of_type("a"), [1, 3]);
    assert_eq!(e.len(), 3);
    e.clear();
    assert!(e.all().is_empty());
}

fn model_engine() -> (GitEngine, InMemoryReadModel) {
    let data = ScenarioBuilder::new()
        .commit("a", files(&[("a.txt", "a\n")]))
        .build();
    let model = InMemoryReadModel::new(&data);
    (
        GitEngine::new(model.engine(), Arc::new(NoopDisposer)),
        model,
    )
}

fn status_options(untracked: UntrackedMode) -> StatusOptions {
    StatusOptions {
        untracked,
        ignored: false,
        paths: Vec::new(),
    }
}

#[test]
fn record_engine_records_calls_in_order_with_their_arguments_and_passes_results_through() {
    smol::block_on(async {
        let (engine, model) = model_engine();
        let info = model.data().repo;
        let rec = Arc::new(Recorder::default());
        let wrapped = record_engine(engine.clone(), &rec);
        let o = CallOptions::default();
        let direct = engine
            .status
            .status(&info, &status_options(UntrackedMode::No), &o)
            .await
            .unwrap();
        let through = wrapped
            .status
            .status(&info, &status_options(UntrackedMode::No), &o)
            .await
            .unwrap();
        assert_eq!(through, direct);
        wrapped
            .status
            .status(&info, &status_options(UntrackedMode::All), &o)
            .await
            .unwrap();
        let calls = rec.calls();
        let shape: Vec<(&str, &str, serde_json::Value)> = calls
            .iter()
            .map(|c| (c.port, c.method, c.args[0].clone()))
            .collect();
        assert_eq!(
            shape,
            [
                (
                    "status",
                    "status",
                    serde_json::to_value(status_options(UntrackedMode::No)).unwrap()
                ),
                (
                    "status",
                    "status",
                    serde_json::to_value(status_options(UntrackedMode::All)).unwrap()
                ),
            ]
        );
        assert_eq!(calls.iter().map(|c| c.seq).collect::<Vec<_>>(), [0, 1]);
        let _: Vec<StatusEntry> = through.entries;
    });
}

#[test]
fn record_engine_forwards_capabilities_and_the_disposer_untouched() {
    let (engine, _model) = model_engine();
    let rec = Arc::new(Recorder::default());
    let wrapped = record_engine(engine.clone(), &rec);
    assert_eq!(wrapped.capabilities, engine.capabilities);
    assert!(Arc::ptr_eq(&wrapped.disposer, &engine.disposer));
    assert!(rec.calls().is_empty());
}

#[test]
fn record_engine_forwards_to_the_same_port_instance_and_leaves_absent_write_ports_absent() {
    // TS: "works on class-based ports whose getters read private state" checks that the Proxy
    // reads members on the real instance; the Rust analogue is that a wrapped port forwards to
    // the same instance, and absent write ports stay absent.
    smol::block_on(async {
        let (engine, model) = model_engine();
        let rec = Arc::new(Recorder::default());
        let wrapped = record_engine(engine, &rec);
        assert!(wrapped.ref_update.is_none());
        assert!(wrapped.commit.is_none());
        let info = model.data().repo;
        let head = wrapped
            .log
            .rev_parse(
                &info,
                &gitaverse_domain::Revspec::parse("HEAD").unwrap(),
                &CallOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(head.as_str().len(), ObjectFormat::Sha1.hex_len());
        assert_eq!(rec.calls_of("log.revParse").len(), 1);
    });
}

#[test]
fn record_engine_records_a_failing_call_then_returns_its_error() {
    smol::block_on(async {
        let (engine, model) = model_engine();
        let rec = Arc::new(Recorder::default());
        let wrapped = record_engine(engine, &rec);
        let info = model.data().repo;
        let r = wrapped
            .log
            .rev_parse(
                &info,
                &gitaverse_domain::Revspec::parse("no-such-branch").unwrap(),
                &CallOptions::default(),
            )
            .await;
        assert!(r.is_err());
        assert_eq!(rec.calls().len(), 1);
    });
}

#[derive(Debug, Clone, PartialEq)]
enum Ev {
    X(i32),
    Y(i32),
    Z,
}

fn name(e: &Ev) -> &'static str {
    match e {
        Ev::X(_) => "x",
        Ev::Y(_) => "y",
        Ev::Z => "z",
    }
}

#[test]
fn subscribe_all_subscribes_to_all_given_types_and_releases_them_together() {
    let bus: EventBus<Ev> = EventBus::new();
    let seen: Arc<Mutex<Vec<(&'static str, Ev)>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let r = subscribe_all(&bus, &["x", "y"], name, move |t, e| {
        sink.lock().unwrap().push((t, e.clone()));
    });
    bus.emit(&Ev::X(1));
    bus.emit(&Ev::Y(2));
    bus.emit(&Ev::Z);
    assert_eq!(*seen.lock().unwrap(), [("x", Ev::X(1)), ("y", Ev::Y(2))]);
    r.release();
    bus.emit(&Ev::X(3));
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert!(bus.is_empty());
}
