//! Port of the `pagination model` and `secret hygiene properties` blocks of
//! `properties.prop.test.ts` (they need the in-memory server; the pure-function properties are
//! in `src/props.rs`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use gitaverse_ports::{HostedPageQuery, HostedPrQuery, HostedPrStateFilter, HostingProviderPort};
use proptest::prelude::*;
use support::fake_gitea::{FailPath, PullSpec, RepoOptions};
use support::{app, make_rig, make_rig_with, none, val};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    #[test]
    fn walking_the_cursors_returns_every_pull_request_exactly_once_for_any_page_size(
        count in 0u64..=40,
        per_page in 1u32..=60,
    ) {
        let rig = make_rig();
        let repo = rig.world.add_repo("acme", "app", RepoOptions::default());
        for i in 1..=count {
            rig.world.add_pull(&repo, PullSpec::number(i));
        }
        let mut seen: Vec<u64> = Vec::new();
        let mut cursor: Option<String> = None;
        for _guard in 0..100 {
            let q = HostedPrQuery {
                page: HostedPageQuery { cursor: cursor.clone(), per_page: Some(per_page) },
                state: Some(HostedPrStateFilter::All),
                ..HostedPrQuery::default()
            };
            let page = val(rig.run(rig.provider.pull_requests().list(&app(), &q, &none())));
            seen.extend(page.items.iter().map(|p| p.number));
            match page.next_cursor {
                None => break,
                Some(c) => cursor = Some(c),
            }
        }
        let count = usize::try_from(count).unwrap();
        prop_assert_eq!(seen.len(), count);
        seen.sort_unstable();
        seen.dedup();
        prop_assert_eq!(seen.len(), count);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(50))]

    #[test]
    fn a_token_the_server_echoes_never_appears_in_the_returned_error(token in "[A-Za-z0-9]{16,40}") {
        let rig = make_rig_with(None, Some(&token));
        rig.world.add_user("z", "other");
        rig.world.fail(FailPath::new(|_, _| true, 401, 1).message(&format!("bad {token}")));
        let r = rig.run(rig.provider.current_user(&none()));
        let e = r.expect_err("a refused token fails");
        prop_assert!(!serde_json::to_string(&e).unwrap().contains(&token));
        let logged = format!("{:?}", rig.logger.records());
        prop_assert!(!logged.contains(&token), "the token was logged");
    }
}
