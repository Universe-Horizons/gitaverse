//! Port of `read/read.prop.test.ts`: argv safety of every built walk, regex escaping of fixed
//! search text, and key/pattern validation.

use gitaverse_domain::{ObjectFormat, RepoRelativePath, Revspec};
use gitaverse_git_parsers::FormatSpec;
use gitaverse_graph::GraphOrder;
use gitaverse_ports::{FileHistoryOptions, GraphQuery, Pathspec, PathspecMagic};
use gitaverse_testing::arb::{arb_oid, arb_ref_name, arb_repo_relative_path};
use proptest::prelude::*;
use regex::Regex;

use crate::file_history::file_history_command;
use crate::graph_source::graph_command;
use crate::internal::{escape_ere, format_caps, has_control_char, valid_config_key, valid_pattern};
use crate::test_support::{fake_installation, repo, strip_prefix};
use crate::test_util::unit;

fn arb_rev() -> BoxedStrategy<Revspec> {
    prop_oneof![
        arb_ref_name().prop_map(|r| Revspec::parse(r.as_str()).unwrap()),
        arb_oid(ObjectFormat::Sha1).prop_map(Revspec::from),
        prop::sample::select(vec![
            "HEAD",
            "HEAD~3",
            "main^2",
            "v1.0^{commit}",
            "HEAD@{2 days ago}"
        ])
        .prop_map(|s| Revspec::parse(s).unwrap()),
    ]
    .boxed()
}

fn arb_magic() -> BoxedStrategy<Option<PathspecMagic>> {
    prop::sample::select(vec![
        None,
        Some(PathspecMagic::Literal),
        Some(PathspecMagic::Glob),
        Some(PathspecMagic::Exclude),
        Some(PathspecMagic::Top),
        Some(PathspecMagic::Icase),
    ])
    .boxed()
}

prop_compose! {
    fn arb_query()(
        include in prop::collection::vec(arb_rev(), 1..=4),
        exclude in prop::collection::vec(arb_rev(), 0..=3),
        date in any::<bool>(),
        limit in proptest::option::of(0u32..=10_000),
        skip in proptest::option::of(0u32..=100),
        since in proptest::option::of(0i64..=(1 << 32)),
        until in proptest::option::of(0i64..=(1 << 32)),
        first_parent in any::<bool>(),
        authors in prop::collection::vec("[^\u{0}]{1,8}", 0..=2),
        paths in prop::collection::vec((arb_repo_relative_path(4), arb_magic()), 0..=3),
    ) -> GraphQuery {
        GraphQuery {
            include,
            exclude,
            order: if date { GraphOrder::Date } else { GraphOrder::Topo },
            limit,
            skip,
            since,
            until,
            first_parent,
            authors,
            paths: paths
                .into_iter()
                .map(|(path, magic)| Pathspec { path, magic })
                .collect(),
        }
    }
}

fn graph_format() -> String {
    FormatSpec::graph(&format_caps(&fake_installation("2.43.0").capabilities)).format
}

proptest! {
    #[test]
    fn revisions_follow_end_of_options_pathspecs_follow_dashdash_options_never_come_from_data(
        q in arb_query()
    ) {
        let u = unit();
        let built = graph_command(&u.ctx(), &repo(), &q).unwrap().try_build();
        prop_assert!(built.is_ok(), "{:?}", built.err());
        let built = built.unwrap();
        let args = strip_prefix(&built.args);
        prop_assert_eq!(args[0].as_str(), "log");
        let eoo = args.iter().position(|a| a == "--end-of-options").unwrap();
        let dashdash = args.iter().position(|a| a == "--").unwrap();
        prop_assert!(eoo > 0);
        prop_assert!(dashdash > eoo);
        // Before the marker: only options built by the engine.
        for a in &args[1..eoo] {
            prop_assert!(a.starts_with('-'), "{a}");
        }
        let mut tips: Vec<String> = q.include.iter().map(|r| r.as_str().to_owned()).collect();
        tips.extend(q.exclude.iter().map(|r| format!("^{r}")));
        prop_assert_eq!(&args[eoo + 1..dashdash], tips.as_slice());
        prop_assert_eq!(args.len() - dashdash - 1, q.paths.len());
        let format = format!("--format={}", graph_format());
        prop_assert!(args.contains(&format));
        let magic = q
            .paths
            .iter()
            .any(|p| p.magic.is_some_and(|m| m != PathspecMagic::Literal));
        prop_assert_eq!(built.args.iter().any(|a| a == "--literal-pathspecs"), !magic);
        prop_assert_eq!(built.env.get("GIT_OPTIONAL_LOCKS").map(String::as_str), Some("0"));
    }

    #[test]
    fn file_history_the_path_is_always_the_single_pathspec_after_dashdash(
        path in arb_repo_relative_path(4),
        follow in any::<bool>(),
        limit in proptest::option::of(0u32..=50),
    ) {
        let u = unit();
        let path = RepoRelativePath::parse(&path).unwrap();
        let opts = FileHistoryOptions { follow, limit, ..FileHistoryOptions::default() };
        let built = file_history_command(&u.ctx(), &repo(), &path, &opts).unwrap().try_build();
        prop_assert!(built.is_ok(), "{:?}", built.err());
        let args = built.unwrap().args;
        let dashdash = args.iter().position(|a| a == "--").unwrap();
        let expected = [path.as_str().to_owned()];
        prop_assert_eq!(&args[dashdash + 1..], expected.as_slice());
        prop_assert_eq!(args.iter().any(|a| a == "--follow"), follow);
    }

    #[test]
    fn an_escaped_string_matches_exactly_itself_as_a_regular_expression(
        s in any::<String>(),
        other in any::<String>(),
    ) {
        let re = Regex::new(&format!("^{}$", escape_ere(&s))).unwrap();
        prop_assert!(re.is_match(&s));
        if other != s {
            prop_assert!(!re.is_match(&other));
        }
    }

    #[test]
    fn accepts_section_subsection_name_keys(
        section in "[A-Za-z0-9][A-Za-z0-9-]{0,9}",
        sub in proptest::option::of("[^\u{0}-\u{1f}\u{7f}]{0,10}"),
        name in "[A-Za-z][A-Za-z0-9-]{0,10}",
    ) {
        let key = match &sub {
            None => format!("{section}.{name}"),
            Some(sub) => format!("{section}.{sub}.{name}"),
        };
        prop_assert!(!sub.as_deref().is_some_and(has_control_char));
        prop_assert!(valid_config_key(&key).is_ok(), "{key:?}");
    }

    #[test]
    fn refuses_keys_and_patterns_with_a_leading_dash_or_control_characters(
        s in any::<String>(),
        c in 0u8..=0x1f,
    ) {
        let ctl = char::from(c);
        let dash_key = format!("-{s}.x");
        let ctl_key = format!("{s}{ctl}.x");
        let dash_pattern = format!("-{s}");
        let ctl_pattern = format!("refs/{s}{ctl}");
        prop_assert!(valid_config_key(&dash_key).is_err());
        prop_assert!(valid_config_key(&ctl_key).is_err());
        prop_assert!(valid_pattern("p", &dash_pattern).is_err());
        prop_assert!(valid_pattern("p", &ctl_pattern).is_err());
    }

    #[test]
    fn accepts_ordinary_ref_patterns(r in arb_ref_name()) {
        prop_assert!(valid_pattern("p", r.as_str()).is_ok());
    }
}

#[test]
fn escapes_every_ere_metacharacter() {
    assert_eq!(
        escape_ere("a.b*c+d?e(f)g[h]i{j}k|l^m$n\\o"),
        "a\\.b\\*c\\+d\\?e\\(f\\)g\\[h\\]i\\{j\\}k\\|l\\^m\\$n\\\\o"
    );
}
