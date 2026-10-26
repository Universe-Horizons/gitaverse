//! Port of `process/fake-process-spawner.test.ts` and
//! `process/controllable-process-spawner.test.ts`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_lite::StreamExt;
use futures_lite::future::{block_on, poll_once, zip};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, ErrorCode, Message, Result, SingleFlight,
};
use gitaverse_ports::{
    ChildProcessHandle, KillMode, ProcessExit, ProcessSpawnerPort, ProcessSpec, ProcessStdin,
};
use regex::Regex;

use super::*;
use crate::clock::FakeClock;

fn spec(args: &[&str]) -> ProcessSpec {
    ProcessSpec {
        executable: PathBuf::from("git"),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        env: [("LANG".to_owned(), "C".to_owned())].into_iter().collect(),
        ..ProcessSpec::default()
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn exit_code(code: i32) -> ProcessExit {
    ProcessExit {
        code: Some(code),
        signal: None,
    }
}

fn exit_signal(signal: &str) -> ProcessExit {
    ProcessExit {
        code: None,
        signal: Some(signal.to_owned()),
    }
}

async fn collect(stream: gitaverse_kernel::BoxStream<'static, Vec<u8>>) -> Vec<u8> {
    stream.collect::<Vec<Vec<u8>>>().await.concat()
}

async fn collect_text(stream: gitaverse_kernel::BoxStream<'static, Vec<u8>>) -> String {
    String::from_utf8(collect(stream).await).unwrap()
}

struct Run {
    out: String,
    err: String,
    exit: ProcessExit,
}

fn run(h: ChildProcessHandle) -> Run {
    let ChildProcessHandle {
        stdout,
        stderr,
        exit,
        ..
    } = h;
    let ((out, err), exit) = block_on(zip(zip(collect_text(stdout), collect_text(stderr)), exit));
    Run { out, err, exit }
}

fn panic_text(f: impl FnOnce()) -> String {
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_err();
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

fn tokens(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn cancelled_token() -> CancellationToken {
    let t = CancellationToken::new();
    t.cancel();
    t
}

// --- argv matching ----------------------------------------------------------------------------

#[test]
fn matches_a_contiguous_run_of_tokens_anywhere_in_args() {
    let args = tokens(&["-c", "core.quotepath=off", "status", "--porcelain=v2", "-z"]);
    let t = |xs: &[&str]| xs.iter().map(|x| ArgvToken::from(*x)).collect::<Vec<_>>();
    assert!(args_match(&t(&["status", "--porcelain=v2"]), &args, false));
    assert!(!args_match(&t(&["status", "-z"]), &args, false));
    assert!(args_match(&[], &args, false));
    assert!(!args_match(&t(&["-z", "extra"]), &args, false));
}

#[test]
fn supports_regular_expressions_stateful_global_regexes_too() {
    // JS global regexes keep `lastIndex`; a Rust `Regex` is stateless, so matching twice gives
    // the same answer.
    let g = ArgvToken::regex("^--format=");
    let toks = [ArgvToken::from("log"), g];
    let args = tokens(&["log", "--format=%H"]);
    assert!(args_match(&toks, &args, false));
    assert!(args_match(&toks, &args, false));
}

#[test]
fn exact_matching_needs_the_same_length() {
    assert!(args_match(
        &[ArgvToken::from("status")],
        &tokens(&["status"]),
        true
    ));
    assert!(!args_match(
        &[ArgvToken::from("status")],
        &tokens(&["status", "-z"]),
        true
    ));
    assert!(args_match(&[], &[], true));
}

#[test]
fn spec_matchers_constrain_executable_and_cwd() {
    let mut s = spec(&["status"]);
    s.cwd = Some(PathBuf::from("/repo with space"));
    let m = |spec: ArgvMatcherSpec| ArgvMatcher::Spec(spec);
    assert!(matches_spec(
        &m(ArgvMatcherSpec {
            args: vec!["status".into()],
            cwd: Some("/repo with space".into()),
            ..ArgvMatcherSpec::default()
        }),
        &s
    ));
    assert!(matches_spec(
        &m(ArgvMatcherSpec {
            cwd: Some(ArgvToken::regex("space$")),
            ..ArgvMatcherSpec::default()
        }),
        &s
    ));
    assert!(!matches_spec(
        &m(ArgvMatcherSpec {
            executable: Some("gpg".into()),
            ..ArgvMatcherSpec::default()
        }),
        &s
    ));
    assert!(!matches_spec(
        &m(ArgvMatcherSpec {
            cwd: Some("/elsewhere".into()),
            ..ArgvMatcherSpec::default()
        }),
        &s
    ));
    assert!(!matches_spec(
        &m(ArgvMatcherSpec {
            cwd: Some("/x".into()),
            ..ArgvMatcherSpec::default()
        }),
        &spec(&["status"])
    ));
    assert!(matches_spec(
        &m(ArgvMatcherSpec {
            args: vec!["status".into()],
            exact: true,
            ..ArgvMatcherSpec::default()
        }),
        &s
    ));
    assert!(matches_spec(
        &ArgvMatcher::predicate(|p| p.args.len() == 1),
        &s
    ));
}

#[test]
fn describes_matchers_and_specs_for_failure_messages() {
    let tokens = ArgvMatcher::Tokens(vec!["a".into(), ArgvToken::regex("b")]);
    assert_eq!(describe_matcher(&tokens), "[\"a\", /b/]");
    assert_eq!(
        describe_matcher(&ArgvMatcher::predicate(|_| true)),
        "<predicate>"
    );
    let detailed = ArgvMatcher::Spec(ArgvMatcherSpec {
        executable: Some("git".into()),
        cwd: Some(ArgvToken::regex("r")),
        args: vec!["x".into()],
        exact: true,
    });
    assert_eq!(
        describe_matcher(&detailed),
        "{ executable=git, cwd=/r/, exact args=[\"x\"] }"
    );
    assert_eq!(
        describe_matcher(&ArgvMatcher::Spec(ArgvMatcherSpec::default())),
        "{ args=[] }"
    );
    assert_eq!(
        describe_spec(&spec(&["commit", "-m", "two words"])),
        "git commit -m \"two words\""
    );
}

// --- FakeProcessSpawner -----------------------------------------------------------------------

#[test]
fn plays_scripted_stdout_chunks_stderr_and_exit_code() {
    let s = FakeProcessSpawner::new();
    s.on(["status"])
        .stdout_chunks(["a", "b", "c"])
        .stderr("warn")
        .exit(3);
    let h = s.spawn(&spec(&["status", "-z"]), &o()).unwrap();
    assert!(h.pid.is_some_and(|p| p > 0));
    let ChildProcessHandle {
        stdout,
        stderr,
        exit,
        ..
    } = h;
    let chunks: Vec<String> = block_on(stdout.collect::<Vec<Vec<u8>>>())
        .into_iter()
        .map(|c| String::from_utf8(c).unwrap())
        .collect();
    assert_eq!(chunks, ["a", "b", "c"]);
    assert_eq!(block_on(collect_text(stderr)), "warn");
    assert_eq!(block_on(exit), exit_code(3));
}

#[test]
fn defaults_to_empty_output_and_exit_0() {
    let s = FakeProcessSpawner::new();
    s.on(["noop"]);
    let r = run(s.spawn(&spec(&["noop"]), &o()).unwrap());
    assert_eq!(
        (r.out.as_str(), r.err.as_str(), r.exit),
        ("", "", exit_code(0))
    );
}

#[test]
fn serves_the_first_registered_unused_response_matcher_precedence() {
    let s = FakeProcessSpawner::new();
    s.on(["log"]).stdout("first");
    s.on(["log"]).stdout("second");
    s.on(["log"]).stdout("fallback").persist();
    let outs: Vec<String> = (0..4)
        .map(|_| run(s.spawn(&spec(&["log"]), &o()).unwrap()).out)
        .collect();
    assert_eq!(outs, ["first", "second", "fallback", "fallback"]);
    let indices: Vec<Option<usize>> = s.calls().iter().map(|c| c.response_index).collect();
    assert_eq!(indices, [Some(0), Some(1), Some(2), Some(2)]);
    s.verify_all_consumed();
}

#[test]
fn a_broad_persistent_response_registered_first_shadows_later_specific_ones() {
    let s = FakeProcessSpawner::new();
    s.on(ArgvMatcher::Tokens(vec![])).stdout("broad").persist();
    s.on(["status"]).stdout("specific");
    assert_eq!(run(s.spawn(&spec(&["status"]), &o()).unwrap()).out, "broad");
    let text = panic_text(|| s.verify_all_consumed());
    assert!(
        text.contains("response #1 [\"status\"] used 0 of 1"),
        "{text}"
    );
}

#[test]
fn times_n_serves_exactly_n_spawns() {
    let s = FakeProcessSpawner::new();
    s.on(["fetch"]).times(2);
    s.spawn(&spec(&["fetch"]), &o()).unwrap();
    assert!(panic_text(|| s.verify_all_consumed()).contains("used 1 of 2"));
    s.spawn(&spec(&["fetch"]), &o()).unwrap();
    s.verify_all_consumed();
    assert!(s.spawn(&spec(&["fetch"]), &o()).is_err());
    assert!(panic_text(|| s.verify_all_consumed()).contains("unexpected spawn: git fetch"));
}

#[test]
fn times_rejects_non_positive_counts() {
    // TS also rejects 1.5; `usize` cannot hold a fraction.
    let s = FakeProcessSpawner::new();
    assert!(
        panic_text(|| {
            s.on(["x"]).times(0);
        })
        .contains("positive integer")
    );
}

#[test]
fn persist_responses_must_be_used_at_least_once() {
    let s = FakeProcessSpawner::new();
    s.on(["gc"]).persist();
    assert!(panic_text(|| s.verify_all_consumed()).contains("at least 1"));
}

#[test]
fn an_unmatched_spawn_is_err_internal_recorded_and_reported() {
    let s = FakeProcessSpawner::new();
    let e = s.spawn(&spec(&["push", "--force"]), &o()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    assert_eq!(
        e.details().command(),
        Some(&["git".to_owned(), "push".to_owned(), "--force".to_owned()][..])
    );
    let calls = s.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].failed);
    assert_eq!(calls[0].response_index, None);
    assert!(panic_text(|| s.verify_all_consumed()).contains("unexpected spawn: git push --force"));
}

#[test]
fn spawn_error_makes_spawn_itself_fail() {
    let s = FakeProcessSpawner::new();
    s.on(ArgvMatcherSpec {
        executable: Some("gpg".into()),
        ..ArgvMatcherSpec::default()
    })
    .spawn_error(ErrorCode::NotFound);
    let gpg = ProcessSpec {
        executable: PathBuf::from("gpg"),
        ..ProcessSpec::default()
    };
    assert_eq!(s.spawn(&gpg, &o()).unwrap_err().code(), ErrorCode::NotFound);
    assert!(s.calls()[0].failed);
    s.verify_all_consumed();
}

#[test]
fn spawn_error_accepts_a_full_app_error() {
    let s = FakeProcessSpawner::new();
    let e = AppError::new(ErrorCode::Io, Message::new("k", "f"));
    s.on(["x"]).spawn_error(e.clone());
    assert_eq!(s.spawn(&spec(&["x"]), &o()).unwrap_err(), e);
}

#[test]
fn records_argv_env_stdin_bytes_and_exit_for_every_spawn() {
    let s = FakeProcessSpawner::new();
    s.on(["apply"]).await_stdin_close();
    let mut sp = spec(&["apply", "--cached"]);
    sp.stdin = ProcessStdin::Bytes(b"patch-1\n".to_vec());
    let h = s.spawn(&sp, &o()).unwrap();
    block_on(h.exit);
    let c = &s.calls()[0];
    assert_eq!(c.args(), ["apply", "--cached"]);
    assert_eq!(c.spec.env.get("LANG").map(String::as_str), Some("C"));
    assert_eq!(c.stdin(), b"patch-1\n");
    assert!(c.stdin_closed());
    assert_eq!(c.exit(), Some(exit_code(0)));
    assert_eq!(c.killed(), None);
    assert_eq!(s.argvs(), [tokens(&["apply", "--cached"])]);
}

#[test]
fn await_stdin_close_waits_for_write_stdin_plus_close_stdin() {
    let s = FakeProcessSpawner::new();
    s.on(["hash-object"]).stdout("oid\n").await_stdin_close();
    let h = s.spawn(&spec(&["hash-object", "--stdin"]), &o()).unwrap();
    block_on(h.control.write_stdin(b"abc"));
    block_on(h.control.write_stdin("déf".as_bytes()));
    assert_eq!(s.calls()[0].exit(), None);
    assert!(!s.calls()[0].stdin_closed());
    h.control.close_stdin();
    h.control.close_stdin();
    let r = run(h);
    assert_eq!(r.out, "oid\n");
    assert_eq!(s.calls()[0].stdin(), "abcdéf".as_bytes());
}

#[test]
fn stdin_ignore_counts_as_closed_and_records_no_bytes() {
    let s = FakeProcessSpawner::new();
    s.on(["x"]).await_stdin_close();
    let mut sp = spec(&["x"]);
    sp.stdin = ProcessStdin::Ignore;
    let h = s.spawn(&sp, &o()).unwrap();
    block_on(h.exit);
    assert!(s.calls()[0].stdin().is_empty());
}

#[test]
fn delay_waits_on_the_injected_clock() {
    let clock = FakeClock::new();
    let s = FakeProcessSpawner::with_clock(Arc::new(clock.clone()));
    s.on(["slow"]).stdout("done").delay_ms(1000);
    let h = s.spawn(&spec(&["slow"]), &o()).unwrap();
    clock.advance_ms(999);
    assert_eq!(s.calls()[0].exit(), None);
    clock.advance_ms(1);
    assert_eq!(s.calls()[0].exit(), Some(exit_code(0)));
    assert_eq!(run(h).out, "done");
}

#[test]
fn delay_without_a_clock_waits_in_real_time() {
    let s = FakeProcessSpawner::new();
    s.on(["slow"]).delay_ms(5);
    let h = s.spawn(&spec(&["slow"]), &o()).unwrap();
    assert_eq!(block_on(h.exit), exit_code(0));
}

#[test]
fn kill_during_a_delay_ends_the_process_with_the_kill_signal_and_no_output() {
    let clock = FakeClock::new();
    let s = FakeProcessSpawner::with_clock(Arc::new(clock.clone()));
    s.on(["slow"]).stdout("never").delay_ms(1000);
    let h = s.spawn(&spec(&["slow"]), &o()).unwrap();
    h.control.kill(KillMode::Graceful);
    h.control.kill(KillMode::Tree);
    let r = run(h);
    assert_eq!(
        (r.out.as_str(), r.err.as_str(), r.exit),
        ("", "", exit_signal("SIGTERM"))
    );
    assert_eq!(s.calls()[0].killed(), Some(KillMode::Graceful));
    assert_eq!(clock.run_all(), 0);
}

#[test]
fn hang_produces_output_but_exits_only_when_killed() {
    let s = FakeProcessSpawner::new();
    s.on(["cat-file", "--batch"]).stdout("partial").hang();
    let h = s.spawn(&spec(&["cat-file", "--batch"]), &o()).unwrap();
    let ChildProcessHandle {
        stdout,
        mut exit,
        control,
        ..
    } = h;
    assert_eq!(block_on(collect_text(stdout)), "partial");
    assert_eq!(block_on(poll_once(&mut exit)), None);
    control.kill(KillMode::Tree);
    assert_eq!(block_on(exit), exit_signal("SIGKILL"));
}

#[test]
fn signal_ends_the_process_by_a_signal() {
    let s = FakeProcessSpawner::new();
    s.on(["x"]).signal("SIGSEGV");
    assert_eq!(
        block_on(s.spawn(&spec(&["x"]), &o()).unwrap().exit),
        exit_signal("SIGSEGV")
    );
}

#[test]
fn an_already_aborted_signal_is_err_cancelled_and_recorded_as_failed() {
    let s = FakeProcessSpawner::new();
    s.on(["x"]);
    let r = s.spawn(&spec(&["x"]), &CallOptions::with_cancel(cancelled_token()));
    assert_eq!(r.unwrap_err().code(), ErrorCode::Cancelled);
    assert!(s.calls()[0].failed);
    assert!(s.calls()[0].stdin_closed());
    assert!(panic_text(|| s.verify_all_consumed()).contains("used 0 of 1"));
}

#[test]
fn a_later_abort_kills_the_process_tree() {
    let s = FakeProcessSpawner::new();
    s.on(["x"]).hang();
    let cancel = CancellationToken::new();
    let h = s
        .spawn(&spec(&["x"]), &CallOptions::with_cancel(cancel.clone()))
        .unwrap();
    cancel.cancel();
    assert_eq!(block_on(h.exit), exit_signal("SIGKILL"));
    assert_eq!(s.calls()[0].killed(), Some(KillMode::Tree));
}

#[test]
fn kill_after_exit_is_ignored() {
    let s = FakeProcessSpawner::new();
    s.on(["x"]).exit(0);
    let h = s.spawn(&spec(&["x"]), &o()).unwrap();
    let ChildProcessHandle { exit, control, .. } = h;
    block_on(exit);
    control.kill(KillMode::Tree);
    assert_eq!(s.calls()[0].killed(), None);
}

#[test]
fn writes_after_close_are_dropped_but_still_resolve() {
    let s = FakeProcessSpawner::new();
    s.on(["x"]).hang();
    let h = s.spawn(&spec(&["x"]), &o()).unwrap();
    block_on(h.control.write_stdin(b"a"));
    h.control.close_stdin();
    block_on(h.control.write_stdin(b"b"));
    assert_eq!(s.calls()[0].stdin(), b"a");
    h.control.kill(KillMode::Graceful);
}

#[test]
fn a_consumer_that_breaks_early_does_not_block_the_process() {
    let s = FakeProcessSpawner::new();
    s.on(["log"]).stdout_chunks(["1", "2", "3"]);
    let h = s.spawn(&spec(&["log"]), &o()).unwrap();
    let ChildProcessHandle {
        mut stdout, exit, ..
    } = h;
    assert_eq!(block_on(stdout.next()), Some(b"1".to_vec()));
    drop(stdout);
    assert_eq!(block_on(exit), exit_code(0));
}

#[test]
fn delivers_large_binary_output_byte_exactly() {
    let big: Vec<u8> = (0..1usize << 20)
        .map(|i| u8::try_from((i * 31) & 0xff).unwrap())
        .collect();
    let s = FakeProcessSpawner::new();
    s.on(["cat-file"])
        .stdout_chunks([&big[..1], &big[1..65536], &big[65536..]]);
    let h = s.spawn(&spec(&["cat-file"]), &o()).unwrap();
    let got = block_on(collect(h.stdout));
    assert_eq!(got.len(), big.len());
    assert_eq!(got, big);
}

#[test]
fn matches_paths_with_spaces_unicode_and_windows_separators_in_args() {
    let s = FakeProcessSpawner::new();
    s.on(ArgvMatcherSpec {
        args: vec!["--".into(), "C:\\Users\\dév\\my file.txt".into()],
        cwd: Some("C:\\Users\\dév".into()),
        ..ArgvMatcherSpec::default()
    })
    .stdout("ok");
    let mut sp = spec(&["add", "--", "C:\\Users\\dév\\my file.txt"]);
    sp.cwd = Some(PathBuf::from("C:\\Users\\dév"));
    assert_eq!(run(s.spawn(&sp, &o()).unwrap()).out, "ok");
}

#[test]
fn regex_tokens_from_the_regex_crate_convert() {
    let token: ArgvToken = Regex::new("^-z$").unwrap().into();
    assert!(args_match(&[token], &tokens(&["-z"]), true));
}

// --- ControllableProcessSpawner ---------------------------------------------------------------

fn cspec(args: &[&str]) -> ProcessSpec {
    ProcessSpec {
        executable: PathBuf::from("/usr/bin/git"),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        ..ProcessSpec::default()
    }
}

#[test]
fn hands_out_processes_in_spawn_order_through_next() {
    let s = ControllableProcessSpawner::new();
    s.spawn(&cspec(&["a"]), &o()).unwrap();
    s.spawn(&cspec(&["b"]), &o()).unwrap();
    assert_eq!(block_on(s.next()).spec().args, ["a"]);
    assert_eq!(block_on(s.next()).spec().args, ["b"]);
    let firsts: Vec<String> = s
        .processes()
        .iter()
        .map(|p| p.spec().args[0].clone())
        .collect();
    assert_eq!(firsts, ["a", "b"]);
}

#[test]
fn next_waits_for_a_future_spawn() {
    let s = ControllableProcessSpawner::new();
    let pending = s.next();
    let pending2 = s.next();
    s.spawn(&cspec(&["first"]), &o()).unwrap();
    s.spawn(&cspec(&["second"]), &o()).unwrap();
    assert_eq!(block_on(pending).spec().args, ["first"]);
    assert_eq!(block_on(pending2).spec().args, ["second"]);
}

#[test]
fn delivers_what_the_test_emits_and_the_exit_code() {
    let s = ControllableProcessSpawner::new();
    let h = s.spawn(&cspec(&["log"]), &o()).unwrap();
    let p = block_on(s.next());
    // TS compares the handle object; the Rust handle moved to the caller, so its pid stands in.
    assert_eq!(Some(p.pid()), h.pid);
    p.emit_stdout("héllo ");
    p.emit_stdout(b"world");
    p.emit_stderr("warning: x");
    p.exit(1);
    p.emit_stdout("ignored after exit");
    p.exit(0);
    let r = run(h);
    assert_eq!(r.out, "héllo world");
    assert_eq!(r.err, "warning: x");
    assert_eq!(r.exit, exit_code(1));
    assert_eq!(p.exited(), Some(exit_code(1)));
    assert!(s.running().is_empty());
}

#[test]
fn end_output_closes_the_pipes_before_the_exit_status_arrives() {
    let s = ControllableProcessSpawner::new();
    let h = s.spawn(&cspec(&["x"]), &o()).unwrap();
    let p = block_on(s.next());
    p.emit_stdout("data");
    p.end_output();
    let ChildProcessHandle { stdout, exit, .. } = h;
    assert_eq!(block_on(collect_text(stdout)), "data");
    assert_eq!(p.exited(), None);
    assert_eq!(s.running(), std::slice::from_ref(&p));
    p.exit_with_signal("SIGPIPE");
    assert_eq!(block_on(exit), exit_signal("SIGPIPE"));
}

#[test]
fn captures_stdin_from_the_spec_and_from_write_stdin() {
    let s = ControllableProcessSpawner::new();
    let h = s.spawn(&cspec(&["apply"]), &o()).unwrap();
    let p = block_on(s.next());
    assert!(!p.stdin_closed());
    block_on(h.control.write_stdin(b"line 1\r\n"));
    block_on(h.control.write_stdin("línea 2\n".as_bytes()));
    assert_eq!(p.stdin(), "line 1\r\nlínea 2\n".as_bytes());
    h.control.close_stdin();
    assert!(p.stdin_closed());
    block_on(h.control.write_stdin(b"dropped"));
    assert_eq!(p.stdin(), "line 1\r\nlínea 2\n".as_bytes());

    let mut given = cspec(&["hash-object"]);
    given.stdin = ProcessStdin::Bytes(b"given".to_vec());
    s.spawn(&given, &o()).unwrap();
    let q = block_on(s.next());
    assert_eq!(q.stdin(), b"given");
    assert!(q.stdin_closed());
}

#[test]
fn exiting_closes_stdin() {
    let s = ControllableProcessSpawner::new();
    s.spawn(&cspec(&["x"]), &o()).unwrap();
    let p = block_on(s.next());
    p.exit(0);
    assert!(p.stdin_closed());
}

#[test]
fn killed_resolves_with_the_first_kill_mode_the_test_decides_when_it_exits() {
    let s = ControllableProcessSpawner::new();
    let h = s.spawn(&cspec(&["fetch"]), &o()).unwrap();
    let p = block_on(s.next());
    assert_eq!(p.kill_mode(), None);
    h.control.kill(KillMode::Graceful);
    h.control.kill(KillMode::Tree);
    assert_eq!(block_on(p.killed()), KillMode::Graceful);
    assert_eq!(p.kill_mode(), Some(KillMode::Graceful));
    assert_eq!(p.exited(), None);
    p.exit_with_signal("SIGTERM");
    assert_eq!(block_on(h.exit), exit_signal("SIGTERM"));
}

#[test]
fn exit_on_kill_ends_a_killed_process_with_the_matching_signal() {
    let s = ControllableProcessSpawner::exiting_on_kill();
    let h = s.spawn(&cspec(&["x"]), &o()).unwrap();
    let p = block_on(s.next());
    h.control.kill(KillMode::Tree);
    assert_eq!(block_on(p.killed()), KillMode::Tree);
    assert_eq!(block_on(h.exit), exit_signal("SIGKILL"));
}

#[test]
fn a_kill_after_exit_does_not_resolve_killed() {
    let s = ControllableProcessSpawner::new();
    let h = s.spawn(&cspec(&["x"]), &o()).unwrap();
    let p = block_on(s.next());
    p.exit(0);
    h.control.kill(KillMode::Tree);
    assert_eq!(p.kill_mode(), None);
    let mut killed = Box::pin(p.killed());
    assert_eq!(block_on(poll_once(&mut killed)), None);
}

#[test]
fn aborting_the_spawn_signal_kills_the_tree_an_aborted_signal_fails_the_spawn() {
    let s = ControllableProcessSpawner::new();
    let cancel = CancellationToken::new();
    let opts = CallOptions::with_cancel(cancel.clone());
    let h = s.spawn(&cspec(&["x"]), &opts).unwrap();
    let p = block_on(s.next());
    cancel.cancel();
    assert_eq!(block_on(p.killed()), KillMode::Tree);
    p.exit_with_signal("SIGKILL");
    block_on(h.exit);
    assert_eq!(
        s.spawn(&cspec(&["y"]), &opts).unwrap_err().code(),
        ErrorCode::Cancelled
    );
    assert_eq!(s.processes().len(), 1);
}

#[test]
fn fail_next_spawn_fails_exactly_one_spawn() {
    let s = ControllableProcessSpawner::new();
    s.fail_next_spawn(ErrorCode::NotFound);
    assert_eq!(
        s.spawn(&cspec(&["x"]), &o()).unwrap_err().code(),
        ErrorCode::NotFound
    );
    assert!(s.spawn(&cspec(&["x"]), &o()).is_ok());
}

#[test]
fn pids_are_distinct() {
    let s = ControllableProcessSpawner::new();
    let a = s.spawn(&cspec(&["a"]), &o()).unwrap();
    let b = s.spawn(&cspec(&["b"]), &o()).unwrap();
    assert_ne!(a.pid, b.pid);
}

// --- singleFlight with ControllableProcessSpawner ---------------------------------------------

/// Runs `git <args>` through `spawner` and returns stdout (what an executor would do).
async fn git_output(
    spawner: Arc<dyn ProcessSpawnerPort>,
    args: Vec<String>,
    cancel: CancellationToken,
) -> Result<String> {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let h = spawner.spawn(&cspec(&refs), &CallOptions::with_cancel(cancel))?;
    let ChildProcessHandle { stdout, exit, .. } = h;
    let out = collect_text(stdout).await;
    exit.await;
    Ok(out)
}

fn reader(
    s: &ControllableProcessSpawner,
    flights: &SingleFlight<String, String>,
    args: &[&str],
    opts: &CallOptions,
) -> gitaverse_kernel::SingleFlightCall<String, String> {
    let spawner: Arc<dyn ProcessSpawnerPort> = Arc::new(s.clone());
    let args = tokens(args);
    flights.run(args.join(" "), opts, move |token| {
        git_output(spawner, args, token)
    })
}

#[test]
fn concurrent_callers_share_one_process() {
    let s = ControllableProcessSpawner::new();
    let flights = SingleFlight::new();
    let a = reader(&s, &flights, &["rev-parse", "HEAD"], &o());
    let b = reader(&s, &flights, &["rev-parse", "HEAD"], &o());
    let driver = async {
        let p = s.next().await;
        p.emit_stdout("abc\n");
        p.exit(0);
    };
    let ((ra, rb), ()) = block_on(zip(zip(a, b), driver));
    assert_eq!(ra.unwrap(), "abc\n");
    assert_eq!(rb.unwrap(), "abc\n");
    assert_eq!(s.processes().len(), 1);
}

#[test]
fn the_process_is_killed_only_when_the_last_subscriber_aborts() {
    let s = ControllableProcessSpawner::exiting_on_kill();
    let flights = SingleFlight::new();
    let (c1, c2) = (CancellationToken::new(), CancellationToken::new());
    let mut a = Box::pin(reader(
        &s,
        &flights,
        &["log"],
        &CallOptions::with_cancel(c1.clone()),
    ));
    let mut b = Box::pin(reader(
        &s,
        &flights,
        &["log"],
        &CallOptions::with_cancel(c2.clone()),
    ));
    assert!(block_on(poll_once(&mut a)).is_none());
    assert!(block_on(poll_once(&mut b)).is_none());
    let p = s.try_next().expect("the shared call spawned git");
    c1.cancel();
    assert_eq!(block_on(a).unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(p.kill_mode(), None);
    c2.cancel();
    assert_eq!(block_on(b).unwrap_err().code(), ErrorCode::Cancelled);
    assert_eq!(block_on(p.killed()), KillMode::Tree);
}

#[test]
fn a_new_caller_after_completion_starts_a_new_process() {
    let s = ControllableProcessSpawner::new();
    let flights = SingleFlight::new();
    let first = reader(&s, &flights, &["status"], &o());
    let ((), r1) = block_on(zip(
        async {
            s.next().await.exit(0);
        },
        first,
    ));
    r1.unwrap();
    let second = reader(&s, &flights, &["status"], &o());
    let ((), r2) = block_on(zip(
        async {
            let p2 = s.next().await;
            p2.emit_stdout("again");
            p2.exit(0);
        },
        second,
    ));
    assert_eq!(r2.unwrap(), "again");
    assert_eq!(s.processes().len(), 2);
}

#[test]
fn delays_use_the_duration_given() {
    // Rust-only: `delay(Duration)` and `delay_ms` agree.
    let clock = FakeClock::new();
    let s = FakeProcessSpawner::with_clock(Arc::new(clock.clone()));
    s.on(["a"]).delay(Duration::from_millis(10));
    let h = s.spawn(&spec(&["a"]), &o()).unwrap();
    clock.advance_ms(10);
    assert_eq!(block_on(h.exit), exit_code(0));
}
