//! Port of `contract/define-contract.test.ts` and `contract/scenario-names.type.test.ts`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures_lite::future::block_on;
use gitaverse_domain::{ObjectFormat, RepoId, RepoPath};

use super::*;

/// A tiny port: a counter.
struct Counter(Cell<u32>);

impl Counter {
    fn next(&self) -> u32 {
        self.0.set(self.0.get() + 1);
        self.0.get()
    }
}

fn info() -> RepositoryInfo {
    RepositoryInfo {
        id: RepoId::parse("r").unwrap(),
        worktree: Some(RepoPath::parse("/r").unwrap()),
        git_dir: RepoPath::parse("/r/.git").unwrap(),
        common_dir: RepoPath::parse("/r/.git").unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

type CounterSubject = ContractSubject<Counter, ContractScenarioName>;

/// The counter suite (TS `counterContract`).
mod counter_contract {
    use super::*;

    pub(super) const NAME: &str = "CounterPort";

    pub(super) async fn counts_up_from_the_scenario_start(make: &ContractMake<CounterSubject>) {
        let s = make.make(ContractScenarioName::Basic).await;
        assert_eq!(s.port.next(), 1);
        assert_eq!(s.port.next(), 2);
    }

    pub(super) async fn makes_independent_subjects_per_call(make: &ContractMake<CounterSubject>) {
        let a = make.make(ContractScenarioName::Basic).await;
        let b = make.make(ContractScenarioName::Empty).await;
        a.port.next();
        assert_eq!(b.port.next(), 1);
    }
}

type Log = Rc<RefCell<Vec<ContractScenarioName>>>;

fn counter_factory(
    made: &Log,
    disposed: &Log,
    with_dispose: bool,
) -> impl Fn(ContractScenarioName) -> std::future::Ready<CounterSubject> + 'static {
    let (made, disposed) = (Rc::clone(made), Rc::clone(disposed));
    move |scenario| {
        made.borrow_mut().push(scenario);
        let subject = ContractSubject::new(Counter(Cell::new(0)), info(), scenario);
        let subject = if with_dispose {
            let disposed = Rc::clone(&disposed);
            subject.with_dispose(move || {
                disposed.borrow_mut().push(scenario);
                std::future::ready(())
            })
        } else {
            subject
        };
        std::future::ready(subject)
    }
}

#[test]
fn ran_both_bindings_and_disposed_every_disposable_subject_after_its_test() {
    use ContractScenarioName::{Basic, Empty};
    let made: Log = Rc::default();
    let disposed: Log = Rc::default();
    for with_dispose in [true, false] {
        let make = ContractMake::new(counter_factory(&made, &disposed, with_dispose));
        block_on(run_contract_case(
            &make,
            counter_contract::counts_up_from_the_scenario_start(&make),
        ));
        let make = ContractMake::new(counter_factory(&made, &disposed, with_dispose));
        block_on(run_contract_case(
            &make,
            counter_contract::makes_independent_subjects_per_call(&make),
        ));
    }
    assert_eq!(counter_contract::NAME, "CounterPort");
    // Two bindings x (1 + 2) subjects.
    assert_eq!(*made.borrow(), [Basic, Basic, Empty, Basic, Basic, Empty]);
    // Within one case, subjects are disposed in reverse creation order.
    assert_eq!(*disposed.borrow(), [Basic, Empty, Basic]);
}

#[test]
fn subjects_are_disposed_when_a_case_panics() {
    // TS `onTestFinished` also runs on failure.
    let made: Log = Rc::default();
    let disposed: Log = Rc::default();
    let make = ContractMake::new(counter_factory(&made, &disposed, true));
    let failing = async {
        make.make(ContractScenarioName::Basic).await;
        panic!("case failed");
    };
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        block_on(run_contract_case(&make, failing));
    }));
    assert!(result.is_err());
    assert_eq!(*disposed.borrow(), [ContractScenarioName::Basic]);
}

crate::bind_contract!(
    counter_binding,
    super::counter_contract,
    |scenario| std::future::ready(ContractSubject::new(Counter(Cell::new(0)), info(), scenario));
    counts_up_from_the_scenario_start,
    makes_independent_subjects_per_call,
);

#[test]
fn scenario_names_are_the_git_fixtures_catalogue_unique() {
    let names: std::collections::BTreeSet<&str> = ContractScenarioName::ALL
        .iter()
        .map(|s| s.as_str())
        .collect();
    assert_eq!(names.len(), ContractScenarioName::ALL.len());
    assert!(ContractScenarioName::ALL.contains(&ContractScenarioName::Basic));
    for s in ContractScenarioName::ALL {
        assert_eq!(ContractScenarioName::parse(s.as_str()), Some(s));
    }
}

/// A suite may narrow the subject (e.g. to require `repo` of a given shape).
struct TruthSubject {
    port: Counter,
    expected_first: u32,
}

impl Disposable for TruthSubject {
    fn take_disposer(&mut self) -> Option<Disposer> {
        None
    }
}

async fn uses_the_ground_truth_from_the_subject(make: &ContractMake<TruthSubject>) {
    let s = make.make(ContractScenarioName::Detached).await;
    assert_eq!(s.port.next(), s.expected_first);
}

#[test]
fn a_suite_may_narrow_the_subject() {
    let make = ContractMake::new(|_| {
        std::future::ready(TruthSubject {
            port: Counter(Cell::new(41)),
            expected_first: 42,
        })
    });
    block_on(run_contract_case(
        &make,
        uses_the_ground_truth_from_the_subject(&make),
    ));
}

#[test]
fn lists_the_same_scenarios_in_the_same_order_as_git_fixtures() {
    // Read in place from the TypeScript catalogue (`scenarioNames` of git-fixtures), until the
    // Rust git-fixtures crate exports its own.
    let source = std::fs::read_to_string(
        gitaverse_test_support::ts_package_dir("git-fixtures").join("src/scenarios.ts"),
    )
    .unwrap();
    let start = source.find("export const scenarioNames = [").unwrap();
    let end = start + source[start..].find("] as const").unwrap();
    let names: Vec<&str> = source[start..end].split('\'').skip(1).step_by(2).collect();
    let ours: Vec<&str> = ContractScenarioName::ALL
        .iter()
        .map(|s| s.as_str())
        .collect();
    assert_eq!(ours, names);
}
