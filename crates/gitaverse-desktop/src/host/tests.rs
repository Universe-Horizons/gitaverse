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

fn key_request(near: Option<&str>) -> FilePickRequest {
    FilePickRequest {
        title: "Choose your SSH private key".to_owned(),
        accept: "Choose".to_owned(),
        near: near.map(str::to_owned),
        filters: Vec::new(),
    }
}

#[gpui::test]
async fn the_file_picker_asks_for_one_file_on_the_foreground(cx: &mut TestAppContext) {
    let (host, requests) = DesktopHost::new(Vec::new(), cx.executor());
    let _served = cx.update(|cx| serve_host_requests_with(requests, FilePicker::Gpui, cx));

    let picked = cx.executor().spawn(host.pick_file(key_request(None)));
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        assert_eq!(options.prompt.as_deref(), Some("Choose"));
        Some(vec!["/home/alex/.ssh/id_ed25519".into()])
    });
    assert_eq!(
        picked.await,
        Ok(Some("/home/alex/.ssh/id_ed25519".to_owned()))
    );

    // Cancelling answers `Ok(None)`.
    let cancelled = cx.executor().spawn(host.pick_file(key_request(None)));
    cx.run_until_parked();
    cx.simulate_path_prompt_response(|_| None);
    assert_eq!(cancelled.await, Ok(None));
}

#[gpui::test]
async fn without_a_foreground_the_file_picker_answers_cancelled(cx: &mut TestAppContext) {
    let (host, requests) = DesktopHost::new(Vec::new(), cx.executor());
    drop(requests);
    assert_eq!(host.pick_file(key_request(None)).await, Ok(None));
}

#[test]
fn the_file_picker_starts_near_the_file_then_in_ssh_then_at_home() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    // No ~/.ssh: the home folder.
    assert_eq!(pick_start_dir(None, Some(home)), Some(home.to_path_buf()));
    std::fs::create_dir(home.join(".ssh")).unwrap();
    assert_eq!(pick_start_dir(None, Some(home)), Some(home.join(".ssh")));
    // The folder of the field's file, also through ~/.
    let keys = home.join("keys");
    std::fs::create_dir(&keys).unwrap();
    let near = keys.join("id_work");
    assert_eq!(
        pick_start_dir(Some(&near.to_string_lossy()), Some(home)),
        Some(keys.clone())
    );
    assert_eq!(
        pick_start_dir(Some("~/keys/id_work"), Some(home)),
        Some(keys)
    );
    // A file in a folder that does not exist, or a relative one: ~/.ssh.
    assert_eq!(
        pick_start_dir(Some("/nonexistent/gitaverse/id"), Some(home)),
        Some(home.join(".ssh"))
    );
    assert_eq!(
        pick_start_dir(Some("id_ed25519"), Some(home)),
        Some(home.join(".ssh"))
    );
    // Without a home folder: only the field's folder.
    assert_eq!(pick_start_dir(None, None), None);
}

#[cfg(target_os = "linux")]
#[test]
fn portal_answers_are_file_uris() {
    use std::path::PathBuf;
    assert_eq!(
        portal::file_path("file:///home/alex/.ssh/id_ed25519"),
        Some(PathBuf::from("/home/alex/.ssh/id_ed25519"))
    );
    assert_eq!(
        portal::file_path("file:///home/alex/My%20Keys/id%25x"),
        Some(PathBuf::from("/home/alex/My Keys/id%x"))
    );
    assert_eq!(
        portal::file_path("file://localhost/tmp/k"),
        Some(PathBuf::from("/tmp/k"))
    );
    assert_eq!(portal::file_path("https://example.com/k"), None);
    assert_eq!(portal::file_path("file:///bad%zz"), None);
}

#[cfg(target_os = "linux")]
#[test]
fn portal_filters_carry_the_name_and_the_globs() {
    let f = portal::file_filter(&gitaverse_ui_model::FilePickFilter {
        name: "SSH public keys (.pub)".to_owned(),
        patterns: vec!["*.pub".to_owned()],
    });
    assert_eq!(f.label(), "SSH public keys (.pub)");
    assert_eq!(f.pattern_filters(), ["*.pub"]);
    assert_eq!(f.mimetype_filters(), Vec::<&str>::new());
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
