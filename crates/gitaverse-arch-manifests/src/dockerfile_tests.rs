use super::*;

#[test]
fn continuation_lines_join_and_comments_inside_them_are_dropped() {
    let text = "# syntax=docker/dockerfile:1\nFROM node:22 AS build\nRUN npm ci \\\n  # a comment\n  && npm run build\n\nEXPOSE 3000\n";
    let all = instructions(text);
    let keywords: Vec<_> = all.iter().map(|i| i.keyword.as_str()).collect();
    assert_eq!(keywords, ["FROM", "RUN", "EXPOSE"]);
    assert_eq!(all[1].args, "npm ci && npm run build");
    assert_eq!((all[1].first, all[1].last), (3, 5));
    assert_eq!((all[2].first, all[2].last), (7, 7));
}

#[test]
fn an_escape_directive_changes_the_continuation_character() {
    let all = instructions("# escape=`\nFROM windows\nRUN a `\n  b\n");
    assert_eq!(all[1].args, "a b");
}

#[test]
fn here_documents_are_skipped() {
    let all = instructions("FROM a\nRUN <<EOF\nENV SECRET=x\nEOF\nCMD go\n");
    let keywords: Vec<_> = all.iter().map(|i| i.keyword.as_str()).collect();
    assert_eq!(keywords, ["FROM", "RUN", "CMD"]);
    assert_eq!((all[1].first, all[1].last), (2, 4));
}

#[test]
fn ports_and_ranges() {
    assert_eq!(expose_ports("80 443/tcp 53/udp $PORT"), [80, 443, 53]);
    assert_eq!(port_range("8000-8002"), [8000, 8001, 8002]);
    assert_eq!(port_range("9-1"), Vec::<u16>::new());
    assert_eq!(port_range("1-65535").len(), 64);
}

#[test]
fn env_and_arg_names_only() {
    assert_eq!(
        env_instruction_names("A=1 B=\"placeholder-value x\" C=3"),
        [Arc::from("A"), Arc::from("B"), Arc::from("C")]
    );
    assert_eq!(
        env_instruction_names("LEGACY placeholder-value more"),
        [Arc::from("LEGACY")]
    );
    assert_eq!(
        arg_names("VERSION=1 TARGET"),
        [Arc::from("VERSION"), Arc::from("TARGET")]
    );
}

#[test]
fn a_final_stage_built_from_an_earlier_one_takes_its_base_image() {
    let text = "FROM rust:1 AS base\nEXPOSE 1\nFROM base AS app\nEXPOSE 2\nCMD [\"app\"]\n";
    let image = image("Dockerfile", text).unwrap();
    assert_eq!(image.base_images, [Arc::from("rust:1")]);
    assert_eq!(image.ports, [1, 2]);
    assert_eq!(image.command.as_deref(), Some("app"));
}

#[test]
fn entrypoint_and_cmd_combine_in_exec_form() {
    let text = "FROM a\nENTRYPOINT [\"node\"]\nCMD [\"server.js\"]\n";
    assert_eq!(
        image("Dockerfile", text).unwrap().command.as_deref(),
        Some("node server.js")
    );
    let text = "FROM a\nCMD [\"x\"]\nENTRYPOINT run.sh\n";
    assert_eq!(
        image("Dockerfile", text).unwrap().command.as_deref(),
        Some("run.sh")
    );
    assert!(image("Dockerfile", "RUN x\n").is_none());
}
