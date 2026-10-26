//! Property tests (ADR-0003 layer P; port of `remote/remote.prop.test.ts`): chunk invariance and
//! render/parse round trips of the progress, push-porcelain, ls-remote and ref-snapshot
//! parsers; validation never lets an option-looking or control-character value through;
//! snapshot diffs replay exactly.

use gitaverse_domain::{ObjectFormat, Oid};
use gitaverse_git_parsers::StreamingParser;
use gitaverse_kernel::redact;
use gitaverse_ports::{
    ProgressEvent, ProgressPhase, ProgressSource, ProgressUpdate, RefChangeKind,
};
use gitaverse_testing::arb::{arb_chunking, arb_oid};
use proptest::prelude::*;

use crate::fetch::{RefSnapshot, diff_snapshots, parse_ref_snapshot};
use crate::parse_ls_remote;
use crate::progress::{ProgressParser, parse_progress_line};
use crate::push::parse_push_porcelain;
use crate::validate::{check_refspec, check_remote_name, check_url, has_control};

const TITLES: [(&str, ProgressPhase); 9] = [
    ("Enumerating objects", ProgressPhase::Enumerating),
    ("Counting objects", ProgressPhase::Counting),
    ("Compressing objects", ProgressPhase::Compressing),
    ("Receiving objects", ProgressPhase::Receiving),
    ("Resolving deltas", ProgressPhase::Resolving),
    ("Unpacking objects", ProgressPhase::Unpacking),
    ("Writing objects", ProgressPhase::Writing),
    ("Updating files", ProgressPhase::CheckingOut),
    ("Filtering content", ProgressPhase::Filtering),
];

fn arb_meter() -> impl Strategy<Value = ProgressUpdate> {
    (
        proptest::sample::select(&TITLES[..]),
        1_u64..=1_000_000,
        0.0_f64..=1.0,
        any::<bool>(),
        any::<bool>(),
        proptest::option::of(0_u64..=1023),
    )
        .prop_map(|((title, phase), total, frac, remote, done, bytes)| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss,
                reason = "total ≤ 10^6 and frac in 0..=1: the product is a small non-negative integer"
            )]
            let current = (total as f64 * frac).floor() as u64;
            ProgressUpdate {
                source: if remote {
                    ProgressSource::Remote
                } else {
                    ProgressSource::Local
                },
                phase,
                title: title.to_owned(),
                current,
                total: Some(total),
                percent: u8::try_from(current * 100 / total).ok(),
                bytes,
                bytes_per_second: bytes,
                done,
            }
        })
}

/// git's rendering of a meter line (`progress.c` `display()`).
fn render(m: &ProgressUpdate) -> String {
    let pct = format!("{:>3}", m.percent.unwrap_or(0));
    let size = m.bytes.map_or_else(String::new, |b| {
        format!(", {b} bytes | {} bytes/s", m.bytes_per_second.unwrap_or(0))
    });
    let line = format!(
        "{}: {pct}% ({}/{}){size}{}",
        m.title,
        m.current,
        m.total.unwrap_or(0),
        if m.done { ", done." } else { "" }
    );
    if m.source == ProgressSource::Remote {
        format!("remote: {line}        ")
    } else {
        line
    }
}

fn arb_message() -> impl Strategy<Value = String> {
    "\\PC{0,40}"
        .prop_map(|s| {
            s.chars()
                .map(|c| {
                    if matches!(c, '\r' | '\n' | '\u{1b}') {
                        ' '
                    } else {
                        c
                    }
                })
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .prop_filter("a message line", |s| {
            !s.is_empty() && matches!(parse_progress_line(s), Some(ProgressEvent::Message(_)))
        })
}

fn arb_stderr() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        (
            prop_oneof![arb_meter().prop_map(|m| render(&m)), arb_message()],
            proptest::sample::select(&["\r", "\n", "\r\n"][..]),
        ),
        0..=30,
    )
    .prop_map(|parts| parts.into_iter().map(|(l, t)| l + t).collect())
}

fn parse_chunks<C: AsRef<[u8]>>(chunks: &[C]) -> Vec<ProgressEvent> {
    let mut p = ProgressParser::new();
    let mut out = Vec::new();
    for c in chunks {
        out.extend(p.push(c.as_ref()));
    }
    out.extend(p.end().unwrap_or_default());
    out
}

fn arb_ref() -> impl Strategy<Value = String> {
    proptest::collection::vec("[a-z0-9][a-z0-9_-]{0,8}", 1..=3)
        .prop_map(|parts| format!("refs/heads/{}", parts.join("/")))
}

fn arb_sha1() -> BoxedStrategy<Oid> {
    arb_oid(ObjectFormat::Sha1)
}

fn arb_refs(max: usize) -> impl Strategy<Value = Vec<(String, Oid)>> {
    proptest::collection::btree_map(arb_ref(), arb_sha1(), 0..=max)
        .prop_map(|m| m.into_iter().collect())
}

fn arb_snapshot() -> impl Strategy<Value = RefSnapshot> {
    arb_refs(15).prop_map(|pairs| {
        let text: String = pairs.iter().map(|(r, o)| format!("{o} {r}\n")).collect();
        parse_ref_snapshot(text.as_bytes())
    })
}

fn arb_domain() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9]{0,10}(\\.[a-z][a-z0-9]{0,10}){0,2}\\.[a-z]{2,4}"
}

fn arb_web_url() -> impl Strategy<Value = String> {
    (
        proptest::sample::select(&["http", "https"][..]),
        arb_domain(),
        "(/[a-zA-Z0-9._~-]{0,8}){0,3}",
        proptest::option::of("[a-z]{1,5}=[a-z0-9]{0,5}"),
    )
        .prop_map(|(scheme, host, path, query)| {
            let query = query.map_or_else(String::new, |q| format!("?{q}"));
            format!("{scheme}://{host}{path}{query}")
        })
}

proptest! {
    // ProgressParser properties

    #[test]
    fn parse_render_meter_equals_meter(m in arb_meter()) {
        prop_assert_eq!(parse_progress_line(&render(&m)), Some(ProgressEvent::Progress(m)));
    }

    #[test]
    fn parse_chunked_bytes_equals_parse_whole_bytes_for_any_chunking(
        (bytes, chunks) in arb_stderr().prop_flat_map(|text| {
            let bytes = text.into_bytes();
            (Just(bytes.clone()), arb_chunking(bytes))
        })
    ) {
        prop_assert_eq!(parse_chunks(&chunks), parse_chunks(&[bytes]));
    }

    #[test]
    fn never_fails_on_arbitrary_bytes_events_are_well_formed(
        bytes in proptest::collection::vec(any::<u8>(), 0..=512)
    ) {
        for e in parse_chunks(&[bytes]) {
            match e {
                ProgressEvent::Message(m) => {
                    prop_assert!(!m.text.contains(['\r', '\n']));
                    prop_assert!(!m.text.trim().is_empty());
                }
                ProgressEvent::Progress(u) => {
                    prop_assert!(u.percent.is_none_or(|p| p <= 100));
                }
            }
        }
    }

    // parser round trips

    #[test]
    fn push_porcelain_parse_render_rows_keeps_flag_refs_and_summary(
        rows in proptest::collection::vec(
            (
                proptest::sample::select(&[' ', '+', '-', '*', '!', '='][..]),
                arb_ref(),
                arb_ref(),
                "[a-z .]{0,12}",
            ),
            0..=12,
        )
    ) {
        let mut lines = vec!["To x".to_owned()];
        for (f, s, d, sum) in &rows {
            let src = if *f == '-' { "" } else { s.as_str() };
            lines.push(format!("{f}\t{src}:{d}\t{sum}"));
        }
        lines.push("Done".to_owned());
        let parsed = parse_push_porcelain(lines.join("\n").as_bytes());
        let got: Vec<(Option<String>, String, String)> = parsed
            .into_iter()
            .map(|u| (u.src, u.dst, u.summary))
            .collect();
        let want: Vec<(Option<String>, String, String)> = rows
            .into_iter()
            .map(|(f, s, d, sum)| ((f != '-').then_some(s), d, sum))
            .collect();
        prop_assert_eq!(got, want);
    }

    #[test]
    fn ls_remote_parse_render_refs_equals_refs(refs in arb_refs(20)) {
        let text: String = refs.iter().map(|(r, o)| format!("{o}\t{r}\n")).collect();
        let parsed = parse_ls_remote(text.as_bytes()).expect("parses");
        let got: Vec<(String, Oid)> = parsed.refs.into_iter().map(|r| (r.name, r.oid)).collect();
        prop_assert_eq!(got, refs);
    }

    #[test]
    fn snapshots_applying_diff_snapshots_before_after_to_before_yields_after(
        before in arb_snapshot(),
        after in arb_snapshot(),
    ) {
        let mut replay = before.clone();
        for c in diff_snapshots(&before, &after) {
            if c.kind == RefChangeKind::Deleted {
                prop_assert_eq!(c.from.as_ref(), before.get(&c.ref_name));
                replay.remove(&c.ref_name);
            } else if let Some(to) = c.to {
                replay.insert(c.ref_name, to);
            }
        }
        prop_assert_eq!(replay, after);
    }

    // validation properties

    #[test]
    fn accepted_names_urls_and_refspecs_never_start_with_dash_nor_contain_control_characters(
        s in proptest::collection::vec(any::<char>(), 0..=30)
            .prop_map(|chars| chars.into_iter().collect::<String>())
    ) {
        for r in [check_remote_name(&s), check_url(&s), check_refspec(&s)] {
            let Ok(v) = r else { continue };
            prop_assert!(!v.starts_with('-'));
            prop_assert!(!has_control(v));
        }
    }

    #[test]
    fn accepted_http_s_urls_never_embed_userinfo(
        url in arb_web_url(),
        user in proptest::collection::vec(any::<char>(), 0..=8)
            .prop_map(|chars| chars.into_iter().collect::<String>()),
    ) {
        let name: String = user
            .chars()
            .filter(|c| !matches!(c, '/' | '?' | '#' | '@') && !c.is_whitespace())
            .collect();
        let name = if name.is_empty() { "u".to_owned() } else { name };
        let with_user = url.replacen("://", &format!("://{name}@"), 1);
        prop_assert!(check_url(&with_user).is_err(), "{}", with_user);
    }

    #[test]
    fn an_accepted_ssh_login_name_is_never_redacted_a_password_always_refused(
        scheme in proptest::sample::select(&["ssh", "git+ssh", "ssh+git"][..]),
        user in "[a-z][a-z0-9_-]{0,8}",
        host in arb_domain(),
        port in proptest::option::of(1_u32..=65_535),
    ) {
        let at = format!("{host}{}/r.git", port.map_or_else(String::new, |p| format!(":{p}")));
        let plain = format!("{scheme}://{user}@{at}");
        prop_assert!(check_url(&plain).is_ok(), "{}", plain);
        prop_assert_eq!(redact(&plain).into_owned(), plain.clone());
        let with_password = format!("{scheme}://{user}:pw@{at}");
        prop_assert!(check_url(&with_password).is_err());
    }
}
