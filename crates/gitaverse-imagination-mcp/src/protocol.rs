//! The Model Context Protocol over newline-delimited JSON-RPC 2.0: `initialize`,
//! `notifications/initialized`, `ping`, `tools/list` and `tools/call`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::tools::{self, Drawer};

/// The protocol version this server speaks.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
/// The versions it accepts from a client (it answers with the client's when listed here).
pub const SUPPORTED_VERSIONS: [&str; 4] = ["2025-06-18", "2025-03-26", "2024-11-05", "2024-10-07"];
/// The server's name in `initialize`.
pub const SERVER_NAME: &str = "gitaverse-imagination-mcp";

/// JSON-RPC: the message is not JSON.
pub const PARSE_ERROR: i64 = -32700;
/// JSON-RPC: the message is not a request.
pub const INVALID_REQUEST: i64 = -32600;
/// JSON-RPC: no such method.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC: bad parameters (also an unknown tool).
pub const INVALID_PARAMS: i64 = -32602;
/// JSON-RPC: the server failed.
pub const INTERNAL_ERROR: i64 = -32603;

const INSTRUCTIONS: &str = "Draws with Gitaverse Imagination's real pen pipeline and brushes. \
Typical session: new_canvas (default 1600 x 1200, white), set_brush, then stroke_path for \
smooth shapes or stroke / strokes for freehand points, render to look at the result (do look, \
and fix what is off with undo or more strokes), and save into a repository folder so the \
drawing opens in the app. Use fill for flat areas inside closed outlines (outlines on one \
layer, colour on a layer below), set_layer to name, hide or reorder layers, and open to go on \
with a saved drawing instead of redrawing it. Coordinates are canvas pixels from the top-left \
corner, y down. Pressure is 0 to 1 (0.4 to 0.7 for normal lines); it is stored as given unless \
set_pressure_curve changed the pen pressure curve (linear by default; canvas_info reports it).";

fn log(message: &str) {
    use std::io::Write as _;
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "[{SERVER_NAME}] {message}");
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn ok(id: &Value, result: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// The server: the protocol state and the drawing.
#[derive(Debug)]
pub struct Server {
    drawer: Drawer,
    initialized: bool,
}

impl Server {
    /// A server that saves renders without a `path` into `out_dir`.
    pub fn new(out_dir: PathBuf) -> Self {
        Self {
            drawer: Drawer::new(out_dir),
            initialized: false,
        }
    }

    /// The drawing state.
    pub fn drawer(&self) -> &Drawer {
        &self.drawer
    }

    /// Whether the client sent `notifications/initialized`.
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Handles one line of input; returns the line to write back, if any.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let response = match serde_json::from_str::<Value>(line) {
            Ok(Value::Array(batch)) => {
                let out: Vec<Value> = batch.into_iter().filter_map(|m| self.handle(m)).collect();
                if out.is_empty() {
                    None
                } else {
                    Some(Value::Array(out))
                }
            }
            Ok(message) => self.handle(message),
            Err(e) => Some(error(
                &Value::Null,
                PARSE_ERROR,
                &format!("parse error: {e}"),
            )),
        };
        response.map(|r| r.to_string())
    }

    /// Handles one JSON-RPC message; returns the response, `None` for a notification.
    pub fn handle(&mut self, message: Value) -> Option<Value> {
        let Value::Object(msg) = message else {
            return Some(error(
                &Value::Null,
                INVALID_REQUEST,
                "a message must be a JSON object",
            ));
        };
        let id = msg.get("id").cloned();
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            // A response to a request of ours (there are none), or garbage.
            return id
                .filter(|_| !msg.contains_key("result") && !msg.contains_key("error"))
                .map(|id| error(&id, INVALID_REQUEST, "a request needs a `method`"));
        };
        let empty = Map::new();
        let params = msg
            .get("params")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let Some(id) = id else {
            if method == "notifications/initialized" {
                self.initialized = true;
            }
            return None;
        };
        let reply = match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str);
                let version = asked
                    .filter(|v| SUPPORTED_VERSIONS.contains(v))
                    .unwrap_or(PROTOCOL_VERSION);
                log(&format!(
                    "initialize: client asked for {}, speaking {version}",
                    asked.unwrap_or("no version")
                ));
                ok(
                    &id,
                    &json!({
                        "protocolVersion": version,
                        "capabilities": {"tools": {"listChanged": false}},
                        "serverInfo": {
                            "name": SERVER_NAME,
                            "title": "Gitaverse Imagination",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                        "instructions": INSTRUCTIONS,
                    }),
                )
            }
            "ping" => ok(&id, &json!({})),
            "tools/list" => ok(&id, &json!({"tools": tools::list()})),
            "tools/call" => self.call(&id, params),
            _ => error(
                &id,
                METHOD_NOT_FOUND,
                &format!("method not found: {method}"),
            ),
        };
        Some(reply)
    }

    fn call(&mut self, id: &Value, params: &Map<String, Value>) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return error(id, INVALID_PARAMS, "tools/call needs a tool `name`");
        };
        let empty = Map::new();
        let args = match params.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(a)) => a,
            Some(_) => return error(id, INVALID_PARAMS, "`arguments` must be an object"),
        };
        let drawer = &mut self.drawer;
        match catch_unwind(AssertUnwindSafe(|| drawer.call(name, args))) {
            Ok(Some(result)) => {
                if result.is_error {
                    log(&format!("{name}: refused"));
                }
                ok(id, &result.to_value())
            }
            Ok(None) => error(id, INVALID_PARAMS, &format!("unknown tool: {name}")),
            Err(_) => {
                log(&format!("{name}: panicked"));
                error(
                    id,
                    INTERNAL_ERROR,
                    &format!("the server failed while running {name}"),
                )
            }
        }
    }
}
