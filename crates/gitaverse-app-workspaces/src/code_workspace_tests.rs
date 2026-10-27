//! Port of `workspaces/code-workspace.test.ts`.

use super::*;

const FILE: &str = "/home/me/ws/app.code-workspace";

fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.unwrap_err().code()
}

fn folder(path: &str, name: Option<&str>) -> CodeWorkspaceFolder {
    CodeWorkspaceFolder {
        path: path.to_owned(),
        name: name.map(str::to_owned),
    }
}

mod strip_json_comments {
    use super::*;

    #[test]
    fn removes_comments_and_trailing_commas_but_keeps_strings() {
        let r =
            strip_json_comments("{ // c\n \"a\": \"x // not\", /* b */ \"b\": [1, 2,], }").unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v, serde_json::json!({"a": "x // not", "b": [1, 2]}));
    }

    #[test]
    fn accepts_a_bom_and_crlf() {
        let r = strip_json_comments("\u{FEFF}{\r\n// x\r\n\"a\": 1\r\n}").unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v, serde_json::json!({"a": 1}));
    }

    #[test]
    fn rejects_unterminated_strings_and_comments() {
        assert_eq!(code(strip_json_comments("{\"a")), ErrorCode::ParseError);
        assert_eq!(code(strip_json_comments("{ /* x")), ErrorCode::ParseError);
    }

    #[test]
    fn rust_only_keeps_escapes_and_non_ascii_text() {
        let r = strip_json_comments("{\"a\\\"b\": \"é\", \"c\": [\"日本\" ,]}").unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v, serde_json::json!({"a\"b": "é", "c": ["日本"]}));
    }
}

mod parse_code_workspace {
    use super::*;

    #[test]
    fn resolves_relative_folders_against_the_file_and_keeps_names() {
        let r = parse_code_workspace(
            r#"{"folders":[{"path":"../a","name":"Alpha"},{"path":"/abs/b"},{"path":"."}]}"#,
            FILE,
        )
        .unwrap();
        assert_eq!(
            r.folders,
            [
                folder("/home/me/a", Some("Alpha")),
                folder("/abs/b", None),
                folder("/home/me/ws", None)
            ]
        );
    }

    #[test]
    fn handles_comments_trailing_commas_and_unicode_names() {
        let r = parse_code_workspace(
            "// hi\n{\"folders\":[{\"path\":\"ü/日本\",\"name\":\"Ünï\"},],}",
            FILE,
        )
        .unwrap();
        assert_eq!(r.folders[0], folder("/home/me/ws/ü/日本", Some("Ünï")));
    }

    #[test]
    fn maps_file_uris_and_skips_remote_ones() {
        let r = parse_code_workspace(
            r#"{"folders":[{"uri":"file:///x/y%20z"},{"uri":"vscode-remote://ssh/x"},{"uri":"nonsense"}]}"#,
            FILE,
        )
        .unwrap();
        assert_eq!(r.folders, [folder("/x/y z", None)]);
        assert_eq!(
            r.skipped,
            [
                SkippedFolder {
                    entry: "vscode-remote://ssh/x".to_owned(),
                    reason: SkippedFolderReason::Remote
                },
                SkippedFolder {
                    entry: "nonsense".to_owned(),
                    reason: SkippedFolderReason::Invalid
                },
            ]
        );
    }

    #[test]
    fn skips_invalid_empty_nul_and_duplicate_entries() {
        let r = parse_code_workspace(
            r#"{"folders":[{"path":""},{"path":"a\u0000b"},5,{"path":"a"},{"path":"./a/"}]}"#,
            FILE,
        )
        .unwrap();
        assert_eq!(r.folders, [folder("/home/me/ws/a", None)]);
        let reasons: Vec<SkippedFolderReason> = r.skipped.iter().map(|s| s.reason).collect();
        assert_eq!(
            reasons,
            [
                SkippedFolderReason::Invalid,
                SkippedFolderReason::Invalid,
                SkippedFolderReason::Invalid,
                SkippedFolderReason::Duplicate
            ]
        );
    }

    #[test]
    fn works_with_windows_paths() {
        let r = parse_code_workspace(
            r#"{"folders":[{"path":"..\\x"},{"path":"D:\\y"}]}"#,
            "C:\\w\\f.code-workspace",
        )
        .unwrap();
        let paths: Vec<&str> = r.folders.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["C:\\x", "D:\\y"]);
    }

    #[test]
    fn no_folders_key_is_an_empty_workspace() {
        assert!(
            parse_code_workspace(r#"{"settings":{}}"#, FILE)
                .unwrap()
                .folders
                .is_empty()
        );
    }

    #[test]
    fn errors() {
        assert_eq!(
            code(parse_code_workspace("[]", FILE)),
            ErrorCode::ParseError
        );
        assert_eq!(
            code(parse_code_workspace(r#"{"folders":3}"#, FILE)),
            ErrorCode::ParseError
        );
        assert_eq!(
            code(parse_code_workspace("{bad", FILE)),
            ErrorCode::ParseError
        );
        assert_eq!(
            code(parse_code_workspace("{}", "rel/f")),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(parse_code_workspace(
                &" ".repeat(MAX_CODE_WORKSPACE_LENGTH + 1),
                FILE
            )),
            ErrorCode::InvalidArgument
        );
        let many = serde_json::json!({
            "folders": (0..5001).map(|i| serde_json::json!({"path": format!("p{i}")})).collect::<Vec<_>>()
        });
        assert_eq!(
            code(parse_code_workspace(&many.to_string(), FILE)),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn file_uri_to_path_and_name() {
        assert_eq!(
            file_uri_to_path("file:///c%3A/Users/x").as_deref(),
            Some("c:/Users/x")
        );
        assert_eq!(
            file_uri_to_path("file://srv/share/x").as_deref(),
            Some("\\\\srv\\share\\x")
        );
        assert_eq!(file_uri_to_path("file:///%E0%A4%A"), None);
        assert_eq!(file_uri_to_path("http://x"), None);
        assert_eq!(code_workspace_name("/a/My.Proj.code-workspace"), "My.Proj");
        assert_eq!(code_workspace_name("/a/.code-workspace"), ".code-workspace");
    }

    #[test]
    fn rust_only_uri_edge_cases() {
        assert_eq!(
            file_uri_to_path("FILE://localhost/x").as_deref(),
            Some("/x")
        );
        assert_eq!(file_uri_to_path("file:///C:").as_deref(), Some("C:/"));
        assert_eq!(file_uri_to_path("file://host").as_deref(), Some("\\\\host"));
        assert_eq!(file_uri_to_path("file:///a%00b"), None);
        assert_eq!(file_uri_to_path("file:///%FF"), None);
        assert_eq!(code_workspace_name("/a/T.CODE-WORKSPACE"), "T");
        assert!(!has_scheme("://x"));
        assert!(has_scheme("vscode-vfs://github/x"));
        // A name of blanks is no name; a non-string name fails the entry.
        let r = parse_code_workspace(
            r#"{"folders":[{"path":"a","name":"  "},{"path":"b","name":3}]}"#,
            FILE,
        )
        .unwrap();
        assert_eq!(r.folders, [folder("/home/me/ws/a", None)]);
        assert_eq!(r.skipped[0].reason, SkippedFolderReason::Invalid);
    }
}
