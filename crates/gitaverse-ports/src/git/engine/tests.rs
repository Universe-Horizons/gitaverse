//! Port of `src/git/engine.test.ts` and `src/git/engine.prop.test.ts`, plus checks of the Rust
//! engine projections.

use std::sync::Arc;

use proptest::prelude::*;

use super::stub::{PortStub, make_engine, make_engine_with, read_engine, write_engine};
use super::{EngineMember, GitEngine, NoopDisposer, engine_has};

mod engine_has {
    use super::*;

    #[test]
    fn is_false_for_every_write_port_of_a_read_only_engine() {
        let engine = make_engine(&[]);
        for key in EngineMember::WRITE {
            assert!(!engine_has(&engine, key), "{}", key.as_str());
        }
    }

    #[test]
    fn is_true_for_every_read_port_capabilities_and_dispose() {
        let engine = make_engine(&[]);
        for key in EngineMember::READ {
            assert!(engine_has(&engine, key), "{}", key.as_str());
        }
        assert!(engine_has(&engine, EngineMember::Dispose));
    }

    #[test]
    fn is_true_for_a_provided_write_port_and_false_for_the_others() {
        let engine = make_engine(&[EngineMember::Stash]);
        assert!(engine_has(&engine, EngineMember::Stash));
        assert!(!engine_has(&engine, EngineMember::Commit));
        assert!(!engine_has(&engine, EngineMember::RefUpdate));
    }

    #[test]
    fn is_true_for_every_port_of_a_full_engine() {
        let engine = make_engine(&EngineMember::WRITE);
        for key in EngineMember::READ.into_iter().chain(EngineMember::WRITE) {
            assert!(engine_has(&engine, key), "{}", key.as_str());
        }
    }

    #[test]
    fn narrows_so_the_port_can_be_used_without_a_check() {
        let engine = make_engine(&[EngineMember::Tag]);
        assert!(engine_has(&engine, EngineMember::Tag), "expected tag port");
        // Rust narrows with the Option itself: a present port is `Some`.
        let Some(tag) = engine.tag.as_ref() else {
            panic!("expected tag port");
        };
        assert_eq!(Arc::strong_count(tag), Arc::strong_count(&engine.log));
    }

    #[test]
    fn treats_a_member_explicitly_set_to_none_as_absent() {
        // Test input: an engine assembled from a full one with a port removed again.
        let mut engine = make_engine(&EngineMember::WRITE);
        engine.stash = None;
        assert!(!engine_has(&engine, EngineMember::Stash));
        assert!(engine_has(&engine, EngineMember::Commit));
    }

    #[test]
    fn sees_ports_that_an_engine_provides_however_it_was_assembled() {
        // TS: a class engine with a getter on its prototype. Rust: a read engine converted with
        // `From` and a port assigned afterwards.
        let stub = Arc::new(PortStub::default());
        let mut engine = GitEngine::from(read_engine(&stub));
        engine.commit = Some(stub.clone());
        assert!(engine_has(&engine, EngineMember::Commit));
        assert!(!engine_has(&engine, EngineMember::Stash));
        assert!(engine_has(&engine, EngineMember::Dispose));
        assert!(!engine_has(&engine, EngineMember::Tag));
    }

    #[test]
    fn does_not_invoke_port_methods_or_dispose() {
        let stub = Arc::new(PortStub::default());
        let engine = make_engine_with(&stub, &EngineMember::WRITE);
        assert!(engine_has(&engine, EngineMember::Dispose));
        for key in EngineMember::READ.into_iter().chain(EngineMember::WRITE) {
            assert!(engine.has(key));
        }
        assert_eq!(stub.calls(), 0);
        // The stub does count calls: disposing is one.
        smol::block_on(engine.dispose());
        assert_eq!(stub.calls(), 1);
    }
}

mod engine_has_properties {
    use super::*;

    fn arb_write_subset() -> impl Strategy<Value = Vec<EngineMember>> {
        proptest::sample::subsequence(EngineMember::WRITE.to_vec(), 0..=EngineMember::WRITE.len())
    }

    proptest! {
        #[test]
        fn reports_exactly_the_provided_write_ports_and_always_the_read_ports(
            provided in arb_write_subset(),
        ) {
            let engine = make_engine(&provided);
            for key in EngineMember::WRITE {
                prop_assert_eq!(engine_has(&engine, key), provided.contains(&key));
            }
            for key in EngineMember::READ {
                prop_assert!(engine_has(&engine, key));
            }
        }

        #[test]
        fn is_monotonic_adding_ports_never_removes_a_capability(
            a in arb_write_subset(),
            b in arb_write_subset(),
        ) {
            let small = make_engine(&a);
            let large = make_engine(&[a.as_slice(), b.as_slice()].concat());
            for key in EngineMember::WRITE {
                if engine_has(&small, key) {
                    prop_assert!(engine_has(&large, key));
                }
            }
        }
    }
}

/// The parts of `ports.type.test.ts` ("engine projections") that are runtime facts in Rust.
mod projections {
    use super::*;

    #[test]
    fn read_and_write_members_partition_the_engine_with_dispose() {
        let mut all: Vec<_> = EngineMember::READ
            .into_iter()
            .chain(EngineMember::WRITE)
            .chain([EngineMember::Dispose])
            .collect();
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count, "READ and WRITE overlap");
        assert_eq!(count, 23);
        for key in EngineMember::WRITE {
            assert!(key.is_write());
        }
        for key in EngineMember::READ {
            assert!(!key.is_write());
        }
        assert!(!EngineMember::Dispose.is_write());
    }

    #[test]
    fn a_full_engine_satisfies_both_projections_and_a_read_engine_only_the_read_one() {
        let stub = Arc::new(PortStub::default());
        let read_only = GitEngine::new(read_engine(&stub), Arc::new(NoopDisposer));
        assert!(read_only.write_engine().is_none());
        assert_eq!(read_only.read_engine().capabilities, read_only.capabilities);

        let full = read_only.clone().with_write(write_engine(&stub));
        assert!(full.write_engine().is_some());
        for key in EngineMember::WRITE {
            assert!(full.has(key));
        }

        // One missing write port: the write projection is unavailable.
        let mut partial = full.clone();
        partial.maintenance = None;
        assert!(partial.write_engine().is_none());
    }

    #[test]
    fn member_names_are_the_ts_keys() {
        assert_eq!(EngineMember::RefUpdate.as_str(), "refUpdate");
        assert_eq!(EngineMember::WorkingTree.as_str(), "workingTree");
        for key in EngineMember::READ.into_iter().chain(EngineMember::WRITE) {
            assert_eq!(serde_json::to_value(key).unwrap(), key.as_str());
        }
    }

    #[test]
    fn debug_lists_the_provided_write_ports() {
        let engine = make_engine(&[EngineMember::Tag, EngineMember::Hooks]);
        let text = format!("{engine:?}");
        assert!(text.contains("\"tag\""));
        assert!(text.contains("\"hooks\""));
        assert!(!text.contains("\"stash\""));
    }
}

mod debug_and_disposer {
    use super::super::EngineDisposer;
    use super::*;

    #[test]
    fn debug_output_names_the_projection_and_the_noop_disposer_resolves() {
        let stub = Arc::new(PortStub::default());
        assert!(format!("{:?}", read_engine(&stub)).starts_with("ReadEngine"));
        assert_eq!(format!("{:?}", write_engine(&stub)), "WriteEngine { .. }");
        smol::block_on(NoopDisposer.dispose());
        assert_eq!(EngineMember::Dispose.as_str(), "dispose");
        assert_eq!(stub.calls(), 0);
    }
}
