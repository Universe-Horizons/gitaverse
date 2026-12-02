//! The binary over real stdio: initialize → tools/list → stroke → render → save.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::needless_pass_by_value,
    missing_docs
)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Client {
    fn start(out: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gitaverse-imagination-mcp"))
            .arg("--out")
            .arg(out)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the server");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn send(&mut self, v: &Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        assert!(!line.is_empty(), "the server closed its output");
        serde_json::from_str(&line).unwrap()
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let reply = self.read();
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], id);
        reply
    }

    fn call(&mut self, id: u64, name: &str, args: Value) -> Value {
        let reply = self.request(id, "tools/call", json!({"name": name, "arguments": args}));
        let result = reply["result"].clone();
        assert_eq!(result["isError"], false, "{name}: {result}");
        result
    }
}

#[test]
fn initialize_list_stroke_render_and_save_over_stdio() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start(&dir.path().join("renders"));

    let init = c.request(
        1,
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        init["result"]["serverInfo"]["name"],
        "gitaverse-imagination-mcp"
    );
    assert!(init["result"]["capabilities"]["tools"].is_object());
    // A notification gets no reply: the next line read is the ping's.
    c.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let ping = c.request(2, "ping", json!({}));
    assert_eq!(ping["result"], json!({}));

    let list = c.request(3, "tools/list", json!({}));
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for want in [
        "new_canvas",
        "set_brush",
        "set_pressure_curve",
        "canvas_info",
        "stroke",
        "strokes",
        "stroke_path",
        "add_layer",
        "select_layer",
        "set_layer_opacity",
        "undo",
        "clear",
        "render",
        "save",
    ] {
        assert!(names.contains(&want), "{want} missing from {names:?}");
    }
    // A brush's stabilizer is a setting of set_brush and of a stroke's own brush.
    let tools = list["result"]["tools"].as_array().unwrap();
    let schema = |name: &str| {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        tool["inputSchema"]["properties"].clone()
    };
    assert_eq!(schema("set_brush")["classic_smoothing"]["type"], "boolean");
    assert_eq!(
        schema("stroke")["brush"]["properties"]["classic_smoothing"]["type"],
        "boolean"
    );
    // So is how long the taper is, from 1 to 8 brush sizes.
    let length = &schema("set_brush")["taper_length"];
    assert_eq!(length["type"], "number");
    assert_eq!(
        (&length["minimum"], &length["maximum"]),
        (&json!(1), &json!(8))
    );
    assert_eq!(
        schema("stroke")["brush"]["properties"]["taper_length"]["type"],
        "number"
    );

    c.call(
        4,
        "new_canvas",
        json!({"width": 400, "height": 300, "name": "Wave"}),
    );
    let drawn = c.call(
        5,
        "stroke",
        json!({"points": [[40, 150, 0.3], [200, 60, 0.8], [360, 150, 0.4]], "brush": {"brush": "marker"}}),
    );
    let text: Value = serde_json::from_str(drawn["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text["drawn"], 1);
    assert!(text["strokes"][0]["stored_points"].as_u64().unwrap() > 10);

    // The pen pressure curve is set, and canvas_info reports it.
    c.call(
        10,
        "set_pressure_curve",
        json!({"firmness": 0.8, "top": 0.7}),
    );
    let info = c.call(11, "canvas_info", json!({}));
    let info: Value = serde_json::from_str(info["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(info["pressure_curve"]["firmness"], 0.8);
    assert_eq!(info["pressure_curve"]["minimum"], 0.0);
    assert_eq!(info["pressure_curve"]["top"], 0.7);

    let render = c.call(6, "render", json!({}));
    let image = &render["content"][1];
    assert_eq!(image["type"], "image");
    assert_eq!(image["mimeType"], "image/png");
    // Base64 of the PNG signature.
    assert!(image["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));
    let info: Value = serde_json::from_str(render["content"][0]["text"].as_str().unwrap()).unwrap();
    // Retina by default: 800 x 600 on disk, returned as is (under 1024).
    assert_eq!(info["width"], 800);
    assert_eq!(info["returned_width"], 800);
    let path = std::path::PathBuf::from(info["path"].as_str().unwrap());
    assert!(std::fs::read(&path).unwrap().starts_with(b"\x89PNG"));

    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let saved = c.call(7, "save", json!({"folder": repo}));
    let saved: Value = serde_json::from_str(saved["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        std::path::PathBuf::from(saved["saved"].as_str().unwrap()),
        repo.join(".imagination/Wave/drawing.json")
    );
    assert!(repo.join(".imagination/Wave/preview.png").is_file());

    // Errors: a bad argument is a tool error, an unknown tool a protocol error.
    let bad = c.request(
        8,
        "tools/call",
        json!({"name": "stroke", "arguments": {"points": [[1, 2, 7]]}}),
    );
    assert_eq!(bad["result"]["isError"], true);
    assert!(
        bad["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("pressure")
    );
    let unknown = c.request(9, "tools/call", json!({"name": "paint", "arguments": {}}));
    assert_eq!(unknown["error"]["code"], -32602);
    c.send(&json!("not an object"));
    assert_eq!(c.read()["error"]["code"], -32600);
    writeln!(c.stdin, "{{ not json").unwrap();
    c.stdin.flush().unwrap();
    assert_eq!(c.read()["error"]["code"], -32700);

    drop(c.stdin);
    assert!(c.child.wait().unwrap().success());
}

#[test]
fn an_older_protocol_version_is_accepted_and_an_unknown_one_answered_with_ours() {
    let mut server = gitaverse_imagination_mcp::Server::new(std::env::temp_dir());
    let init = |server: &mut gitaverse_imagination_mcp::Server, v: &str| {
        server
            .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": v}}))
            .unwrap()["result"]["protocolVersion"]
            .clone()
    };
    assert_eq!(init(&mut server, "2024-11-05"), "2024-11-05");
    assert_eq!(init(&mut server, "2025-03-26"), "2025-03-26");
    assert_eq!(init(&mut server, "1999-01-01"), "2025-06-18");
    assert!(
        server
            .handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .is_none()
    );
    assert!(server.is_initialized());
}
