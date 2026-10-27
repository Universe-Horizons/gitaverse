//! The window half of the bridge: launch paths, the folder picker on the foreground and the
//! terminal (with stand-in programs; no real terminal is started).

use gpui::TestAppContext;

use super::*;

#[gpui::test]
async fn launch_paths_are_the_folders_of_the_command_line(cx: &mut TestAppContext) {
    let (host, _requests) = DesktopHost::new(vec!["/home/ana/code/shop".to_owned()], cx.executor());
    assert_eq!(host.launch_paths().await, ["/home/ana/code/shop"]);
}

#[gpui::test]
async fn the_folder_picker_opens_on_the_foreground_and_answers_the_bridge(cx: &mut TestAppContext) {
    let (host, requests) = DesktopHost::new(Vec::new(), cx.executor());
    let _served = cx.update(|cx| serve_host_requests(requests, cx));

    let picked = cx.executor().spawn(host.pick_folder());
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files && !options.multiple);
        assert_eq!(options.prompt.as_deref(), Some(PICK_FOLDER_TITLE));
        Some(vec!["/home/ana/code/shop".into()])
    });
    assert_eq!(picked.await.as_deref(), Some("/home/ana/code/shop"));

    // Cancelling answers `None`.
    let cancelled = cx.executor().spawn(host.pick_folder());
    cx.run_until_parked();
    cx.simulate_path_prompt_response(|_| None);
    assert_eq!(cancelled.await, None);
}

#[gpui::test]
async fn without_a_foreground_the_picker_answers_cancelled(cx: &mut TestAppContext) {
    let (host, requests) = DesktopHost::new(Vec::new(), cx.executor());
    drop(requests);
    assert_eq!(host.pick_folder().await, None);
}

#[gpui::test]
async fn the_terminal_answers_unavailable_when_no_program_starts(cx: &mut TestAppContext) {
    let (host, _requests) = DesktopHost::with_terminals(
        Vec::new(),
        cx.executor(),
        Box::new(|_| vec![Candidate::new("/nonexistent/gitaverse-no-terminal", &[])]),
    );
    let dir = std::env::temp_dir().to_string_lossy().into_owned();
    let error = host.open_terminal(dir).await.expect_err("no terminal");
    assert_eq!(error.code, "Unavailable");
    assert_eq!(error.message, NO_TERMINAL);
}

#[cfg(unix)]
#[gpui::test]
async fn a_started_terminal_answers_ok_and_is_reaped(cx: &mut TestAppContext) {
    let (host, _requests) = DesktopHost::with_terminals(
        Vec::new(),
        cx.executor(),
        Box::new(|cwd| {
            assert_ne!(cwd, "");
            vec![
                Candidate::new("/nonexistent/gitaverse-no-terminal", &[]),
                Candidate::new("true", &[]),
            ]
        }),
    );
    let dir = std::env::temp_dir().to_string_lossy().into_owned();
    assert!(host.open_terminal(dir).await.is_ok());
    // The reaper polls until the program has exited (`true` exits at once).
    cx.executor().advance_clock(TERMINAL_REAP_POLL * 3);
    cx.run_until_parked();
}
