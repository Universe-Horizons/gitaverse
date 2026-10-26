//! The askpass helper program (the Rust counterpart of the TypeScript `askpass.cjs` script):
//! git or ssh runs it (through the session's launcher) with the prompt as arguments; it sends
//! the prompt and the session token to the bridge's listener, and prints the answer on stdout.
//!
//! It runs in its own short-lived process, so it uses blocking `std` I/O and the wall clock;
//! the bridge itself is asynchronous.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// The listener address the helper connects to (a Unix socket path or `tcp:<host>:<port>`).
pub const ASKPASS_SOCKET_ENV: &str = "GITAVERSE_ASKPASS_SOCKET";
/// The session token (hex) the helper presents.
pub const ASKPASS_TOKEN_ENV: &str = "GITAVERSE_ASKPASS_TOKEN";
/// How long the helper waits for an answer, in milliseconds (set by the launcher script).
pub const ASKPASS_TIMEOUT_ENV: &str = "GITAVERSE_ASKPASS_TIMEOUT_MS";

/// The helper's wait when the launcher sets none: the bridge's default request timeout plus
/// 10 s.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5 * 60 + 10);

/// Longest reply line read from the bridge.
const MAX_REPLY_BYTES: usize = 1024 * 1024;

trait Channel: Read + Write {}

impl<T: Read + Write> Channel for T {}

fn connect(address: &str, timeout: Duration) -> io::Result<Box<dyn Channel>> {
    if let Some(rest) = address.strip_prefix("tcp:") {
        let (host, port) = rest
            .rsplit_once(':')
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let port: u16 = port
            .parse()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let addr = (host, port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::from(io::ErrorKind::AddrNotAvailable))?;
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        return Ok(Box::new(stream));
    }
    #[cfg(unix)]
    {
        let stream = std::os::unix::net::UnixStream::connect(address)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Box::new(stream))
    }
    #[cfg(not(unix))]
    {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

/// Sends one request and returns the answer, or `None` when declined or on any failure.
fn ask(address: &str, token: &str, prompt: &str, timeout: Duration) -> Option<String> {
    let deadline = Instant::now() + timeout;
    let mut channel = connect(address, timeout).ok()?;
    let request = serde_json::json!({ "v": 1, "token": token, "prompt": prompt });
    let mut line = serde_json::to_vec(&request).ok()?;
    line.push(b'\n');
    channel.write_all(&line).ok()?;
    channel.flush().ok()?;
    let mut reply = Vec::new();
    let mut chunk = [0_u8; 4096];
    let end = loop {
        if Instant::now() >= deadline {
            return None;
        }
        let n = channel.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        reply.extend_from_slice(chunk.get(..n)?);
        if let Some(end) = reply.iter().position(|b| *b == b'\n') {
            break end;
        }
        if reply.len() > MAX_REPLY_BYTES {
            return None;
        }
    };
    let value: serde_json::Value = serde_json::from_slice(reply.get(..end)?).ok()?;
    if value.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    value
        .get("answer")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

/// Runs the helper: `args` are the prompt words, `env` reads the helper's environment, the
/// answer goes to `out` followed by a newline. Returns the process exit code: `0` when an
/// answer was printed, `1` when the address or token is missing, the bridge declined, did not
/// answer in time or could not be reached (git then reports the authentication failure).
pub fn run_askpass_helper<I>(
    args: I,
    env: &dyn Fn(&str) -> Option<String>,
    out: &mut dyn Write,
) -> u8
where
    I: IntoIterator<Item = String>,
{
    let (Some(address), Some(token)) = (env(ASKPASS_SOCKET_ENV), env(ASKPASS_TOKEN_ENV)) else {
        return 1;
    };
    if address.is_empty() || token.is_empty() {
        return 1;
    }
    let prompt = args.into_iter().collect::<Vec<_>>().join(" ");
    let timeout = env(ASKPASS_TIMEOUT_ENV)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map_or(DEFAULT_TIMEOUT, Duration::from_millis);
    let Some(answer) = ask(&address, &token, &prompt, timeout) else {
        return 1;
    };
    let written = out
        .write_all(answer.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush());
    u8::from(written.is_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_an_address_or_token_the_helper_fails_closed() {
        let mut out = Vec::new();
        assert_eq!(run_askpass_helper(Vec::new(), &|_| None, &mut out), 1);
        let only_socket = |k: &str| (k == ASKPASS_SOCKET_ENV).then(|| "/nowhere".to_owned());
        assert_eq!(run_askpass_helper(Vec::new(), &only_socket, &mut out), 1);
        assert!(out.is_empty());
    }
}
