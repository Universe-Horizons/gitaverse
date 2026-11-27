#!/usr/bin/env python3
"""Drive gitaverse-imagination-mcp without an MCP host.

Starts the server, runs the MCP handshake, sends a list of tool calls and saves every image
the server returns.

    call.py calls.json              # calls from a file
    echo '[...]' | call.py -        # calls from stdin
    call.py --list                  # print the tools and their descriptions

The calls are a JSON array (or {"calls": [...]}) of objects:

    [
      {"tool": "new_canvas", "arguments": {"width": 800, "height": 600}},
      {"tool": "stroke_path", "arguments": {"svg_path": "M 100 300 C 300 100 500 500 700 300",
                                            "pressure": [0.3, 0.8]}},
      {"tool": "render"}
    ]

Options:
    --server PATH   the server binary (default: $GITAVERSE_IMAGINATION_MCP, else the newest of
                    target/release and target/debug in this repository)
    --out DIR       where images are saved (default: ./mcp-out, created on the first call).
                    A render without its own `path` saves its full-size PNG as NN-render.png
                    (NN is the call's number); when the image returned to the client is
                    smaller, it is saved beside it as NN-render-returned.png
    --quiet         print only errors and the saved image paths

Exit status: 0 when every call succeeded, 1 when a call returned an error, 2 for bad usage.
"""

import argparse
import base64
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
BINARY = "gitaverse-imagination-mcp" + (".exe" if os.name == "nt" else "")


def find_server():
    env = os.environ.get("GITAVERSE_IMAGINATION_MCP")
    if env:
        return Path(env)
    found = [REPO / "target" / p / BINARY for p in ("release", "debug")]
    found = [p for p in found if p.exists()]
    if not found:
        sys.exit(
            "call.py: no server binary found; build it with "
            "`cargo build --release -p gitaverse-imagination-mcp` or pass --server"
        )
    return max(found, key=lambda p: p.stat().st_mtime)


class Client:
    def __init__(self, server, out_dir):
        self.proc = subprocess.Popen(
            [str(server), "--out", str(out_dir)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )
        self.next_id = 1

    def send(self, message):
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def request(self, method, params=None):
        rid = self.next_id
        self.next_id += 1
        message = {"jsonrpc": "2.0", "id": rid, "method": method}
        if params is not None:
            message["params"] = params
        self.send(message)
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("the server closed its output (see its log above)")
            reply = json.loads(line)
            if reply.get("id") == rid:
                if "error" in reply:
                    raise RuntimeError(f"{method}: {reply['error'].get('message')}")
                return reply["result"]

    def close(self):
        self.proc.stdin.close()
        self.proc.wait(timeout=30)


def main():
    ap = argparse.ArgumentParser(description="Drive gitaverse-imagination-mcp over stdio.")
    ap.add_argument("calls", nargs="?", help="JSON file of tool calls, or - for stdin")
    ap.add_argument("--server", type=Path)
    ap.add_argument("--out", type=Path, default=Path("mcp-out"))
    ap.add_argument("--list", action="store_true", help="print the tools and exit")
    ap.add_argument("--quiet", action="store_true")
    a = ap.parse_args()
    if not a.list and not a.calls:
        ap.print_usage(sys.stderr)
        return 2

    calls = []
    if a.calls:
        text = sys.stdin.read() if a.calls == "-" else Path(a.calls).read_text(encoding="utf-8")
        data = json.loads(text)
        calls = data["calls"] if isinstance(data, dict) else data
        if not isinstance(calls, list):
            sys.exit("call.py: the calls must be a JSON array")

    if calls:
        a.out.mkdir(parents=True, exist_ok=True)
    # The server's own numbered files only for renders given no path (none from this script).
    server_out = a.out.resolve() if calls else Path(tempfile.gettempdir()) / "gitaverse-imagination-mcp"
    client = Client(a.server or find_server(), server_out)
    failed = 0
    try:
        init = client.request(
            "initialize",
            {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "call.py", "version": "1"},
            },
        )
        client.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        if not a.quiet:
            print(f"# {init['serverInfo']['name']} {init['serverInfo']['version']}, "
                  f"protocol {init['protocolVersion']}")
        if a.list:
            for tool in client.request("tools/list")["tools"]:
                print(f"\n## {tool['name']}\n{tool['description']}")
                print(json.dumps(tool["inputSchema"], indent=2))
        for n, call in enumerate(calls, 1):
            name = call.get("tool") or call.get("name")
            args = dict(call.get("arguments", {}))
            if name == "render" and "path" not in args:
                args["path"] = str((a.out / f"{n:02d}-render.png").resolve())
            result = client.request("tools/call", {"name": name, "arguments": args})
            status = "ERROR" if result.get("isError") else "ok"
            if result.get("isError"):
                failed += 1
            if not a.quiet or result.get("isError"):
                print(f"\n# {n:02d} {name}: {status}")
            info = {}
            for item in result.get("content", []):
                if item.get("type") != "text":
                    continue
                if not a.quiet or result.get("isError"):
                    print(item["text"])
                try:
                    info = json.loads(item["text"])
                except ValueError:
                    pass
            for item in result.get("content", []):
                if item.get("type") != "image":
                    continue
                full = info.get("path") if isinstance(info, dict) else None
                same = isinstance(info, dict) and info.get("width") == info.get("returned_width")
                if full and same:
                    print(f"image: {full}")
                    continue
                path = Path(full).with_name(Path(full).stem + "-returned.png") if full \
                    else a.out / f"{n:02d}-{name}.png"
                path.write_bytes(base64.b64decode(item["data"]))
                if full:
                    print(f"image: {full} (returned copy: {path})")
                else:
                    print(f"image: {path}")
    finally:
        client.close()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
