//! `gitaverse-imagination-mcp`: the MCP server on stdin and stdout (one JSON-RPC message per
//! line). Logs go to stderr.
//!
//! ```text
//! gitaverse-imagination-mcp [--out <folder for renders>]
//! ```
//!
//! Renders without a `path` are saved in `--out`, else `$GITAVERSE_IMAGINATION_MCP_OUT`, else
//! `<temp>/gitaverse-imagination-mcp`.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use gitaverse_imagination_mcp::Server;

const USAGE: &str = "gitaverse-imagination-mcp: draws with Gitaverse Imagination over MCP (stdio).

Usage: gitaverse-imagination-mcp [--out <folder>]

  --out <folder>  where renders without a `path` are saved
                  (default: $GITAVERSE_IMAGINATION_MCP_OUT, else <temp>/gitaverse-imagination-mcp)
  --version       print the version
  --help          print this help

Register it in Claude Code with:
  claude mcp add gitaverse-imagination -- <path to this binary>
";

fn main() -> ExitCode {
    let mut out_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => {
                let Some(dir) = args.next() else {
                    let _ = std::io::stderr().write_all(b"--out needs a folder\n");
                    return ExitCode::from(2);
                };
                out_dir = Some(PathBuf::from(dir));
            }
            "--help" | "-h" => {
                let _ = std::io::stdout().write_all(USAGE.as_bytes());
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                let _ = writeln!(
                    std::io::stdout(),
                    "gitaverse-imagination-mcp {}",
                    env!("CARGO_PKG_VERSION")
                );
                return ExitCode::SUCCESS;
            }
            other => {
                let _ = writeln!(std::io::stderr(), "unknown argument `{other}`\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let out_dir = out_dir
        .or_else(|| std::env::var_os("GITAVERSE_IMAGINATION_MCP_OUT").map(PathBuf::from))
        .unwrap_or_else(|| std::env::temp_dir().join("gitaverse-imagination-mcp"));
    let _ = writeln!(
        std::io::stderr(),
        "[gitaverse-imagination-mcp] ready on stdio; renders go to {}",
        out_dir.display()
    );
    let mut server = Server::new(out_dir);
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if let Some(reply) = server.handle_line(&line)
            && (stdout.write_all(reply.as_bytes()).is_err()
                || stdout.write_all(b"\n").is_err()
                || stdout.flush().is_err())
        {
            break;
        }
    }
    ExitCode::SUCCESS
}
