//! `gitaverse-os-test-child`: the child program of this crate's real-process integration tests
//! (the Rust counterpart of the `node -e <script>` children of the TypeScript tests). Built only
//! with the `test-child` feature, which the crate's own dev-dependency turns on.
//!
//! The first argument selects the behaviour; see `run`.

use std::io::{Read as _, Write as _};
use std::time::Duration;

fn out(bytes: &[u8]) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(bytes);
    let _ = stdout.flush();
}

fn err(bytes: &[u8]) {
    let mut stderr = std::io::stderr().lock();
    let _ = stderr.write_all(bytes);
    let _ = stderr.flush();
}

fn number(arg: Option<&String>) -> usize {
    arg.and_then(|a| a.parse().ok()).unwrap_or(0)
}

fn sleep_forever() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn read_stdin() -> Vec<u8> {
    let mut input = Vec::new();
    let _ = std::io::stdin().lock().read_to_end(&mut input);
    input
}

fn run(args: &[String]) -> i32 {
    let mode = args.get(1).map_or("", String::as_str);
    let rest = args.get(2..).unwrap_or_default();
    match mode {
        // Every environment variable as `NAME=value` lines, sorted.
        "env" => {
            let mut vars: Vec<String> = std::env::vars().map(|(k, v)| format!("{k}={v}")).collect();
            vars.sort();
            out(vars.join("\n").as_bytes());
        }
        // The remaining arguments as a JSON array.
        "argv" => out(serde_json::to_string(rest).unwrap_or_default().as_bytes()),
        "exit" => return i32::try_from(number(rest.first())).unwrap_or(1),
        // `o<i>` on stdout and `e<i>` on stderr, alternating.
        "interleave" => {
            for i in 0..number(rest.first()) {
                out(format!("o{i}\n").as_bytes());
                err(format!("e{i}\n").as_bytes());
            }
        }
        // <n> MiB of the byte pattern `i & 0xff`.
        "pattern" => {
            let chunk: Vec<u8> = (0..1usize << 20)
                .map(|i| u8::try_from(i & 0xff).unwrap_or(0))
                .collect();
            let mut stdout = std::io::stdout().lock();
            for _ in 0..number(rest.first()) {
                if stdout.write_all(&chunk).is_err() {
                    return 1;
                }
            }
            let _ = stdout.flush();
        }
        // <n> chunks of 64 KiB of `x`.
        "fill" => {
            let chunk = vec![b'x'; 64 * 1024];
            let mut stdout = std::io::stdout().lock();
            for _ in 0..number(rest.first()) {
                if stdout.write_all(&chunk).is_err() {
                    return 1;
                }
            }
            let _ = stdout.flush();
        }
        "stdin-echo" => {
            let input = read_stdin();
            let mut reply = b"got:".to_vec();
            reply.extend_from_slice(&input);
            out(&reply);
        }
        "stdin-count" => out(read_stdin().len().to_string().as_bytes()),
        "stdin-eof" => {
            let _ = read_stdin();
            out(b"eof");
        }
        "self-kill" => {
            #[cfg(unix)]
            {
                let _ = rustix::process::kill_process(
                    rustix::process::getpid(),
                    rustix::process::Signal::KILL,
                );
                sleep_forever();
            }
            #[cfg(not(unix))]
            return 137;
        }
        "ready-sleep" => {
            out(b"ready");
            sleep_forever();
        }
        "sleep" => sleep_forever(),
        // Starts a grandchild that sleeps, prints its pid and sleeps.
        "grandchild" => {
            let Ok(me) = std::env::current_exe() else {
                return 2;
            };
            let spawned = std::process::Command::new(me)
                .arg("sleep")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            let Ok(child) = spawned else {
                return 2;
            };
            out(format!("{}\n", child.id()).as_bytes());
            sleep_forever();
        }
        "cwd" => {
            let cwd = std::env::current_dir().unwrap_or_default();
            out(cwd.to_string_lossy().as_bytes());
        }
        // What a second store instance does: writes `<file>.ext.tmp` and renames it over
        // `<file>`.
        "replace" => {
            let (Some(file), Some(content)) = (rest.first(), rest.get(1)) else {
                return 2;
            };
            let tmp = format!("{file}.ext.tmp");
            if std::fs::write(&tmp, content).is_err() || std::fs::rename(&tmp, file).is_err() {
                return 1;
            }
        }
        "lines" => {
            for i in 0..number(rest.first()) {
                out(format!("line {i}\n").as_bytes());
            }
        }
        _ => return 64,
    }
    0
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    std::process::exit(run(&args));
}
