//! Port of `write/write.prop.test.ts`.

use gitaverse_git_parsers::cquote_path;
use gitaverse_ports::{BranchDeleteOptions, ExpectedOld, UpdatableRef};
use gitaverse_testing::arb::{
    OidFormat, arb_branch_name, arb_oid, arb_ref_name, arb_repo_relative_path,
};
use proptest::prelude::*;

use crate::commit::parse_verify_output;
use crate::fixtures::{FakeStack, o, run};
use crate::working_tree::parse_clean_output;
use gitaverse_domain::SignatureState;

proptest! {
    /// parseCleanOutput round-trips any path through git C quoting.
    #[test]
    fn parse_clean_output_round_trips_any_path_through_git_c_quoting(p in arb_repo_relative_path(4)) {
        let out = format!("Removing {}\n", cquote_path(&p));
        let parsed: Vec<String> = parse_clean_output(out.as_bytes())
            .iter()
            .map(|x| x.as_str().to_owned())
            .collect();
        prop_assert_eq!(parsed, vec![p]);
    }

    /// parseVerifyOutput never panics and BADSIG always wins.
    #[test]
    fn parse_verify_output_never_panics_and_badsig_always_wins(noise in ".*", exit in 0i32..=255) {
        let _ = parse_verify_output(exit, &noise);
        let with_bad = format!("{noise}\n[GNUPG:] BADSIG K X\n[GNUPG:] GOODSIG K X\n");
        prop_assert_eq!(
            parse_verify_output(exit, &with_bad).map(|s| s.state),
            Some(SignatureState::Bad)
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    /// BranchCli passes any valid branch name after --end-of-options.
    #[test]
    fn branch_cli_passes_any_valid_branch_name_after_end_of_options(name in arb_branch_name()) {
        let s = FakeStack::new();
        s.spawner.on(["branch"]).exit(0);
        let _ = run(s.engine.branch.delete(
            &s.repo,
            &BranchDeleteOptions { name: name.clone(), force: false },
            &o(),
        ));
        let argv = s.argvs().into_iter().next().unwrap_or_default();
        let eoo = argv.iter().position(|a| a == "--end-of-options");
        prop_assert!(eoo.is_some_and(|i| i > 0));
        let short = name.as_str().strip_prefix("refs/heads/").unwrap_or_default().to_owned();
        prop_assert_eq!(argv[eoo.unwrap_or_default() + 1..].to_vec(), vec![short]);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    /// RefUpdateCli places any CAS pair after --end-of-options.
    #[test]
    fn ref_update_cli_places_any_cas_pair_after_end_of_options(
        name in arb_ref_name(),
        new in arb_oid(OidFormat::Sha1),
        old in arb_oid(OidFormat::Sha1),
        reason in ".*",
    ) {
        let s = FakeStack::new();
        s.spawner.on(["update-ref"]).exit(0);
        let r = run(s.engine.ref_update.update(
            &s.repo,
            &UpdatableRef::Ref(name.clone()),
            &new,
            &ExpectedOld::Oid(old.clone()),
            &format!("r {reason}"),
            &o(),
        ));
        if r.is_err() {
            // Only NUL in the reason is refused (by the builder).
            prop_assert!(reason.contains('\0'));
            return Ok(());
        }
        let argv = s.argvs().into_iter().next().unwrap_or_default();
        let eoo = argv.iter().position(|a| a == "--end-of-options").unwrap_or_default();
        prop_assert_eq!(
            argv[eoo + 1..].to_vec(),
            vec![name.as_str().to_owned(), new.to_string(), old.to_string()]
        );
        prop_assert!(!argv[eoo - 1].contains('\n'));
    }
}
