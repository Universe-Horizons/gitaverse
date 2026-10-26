//! Port of `gpg-cli.contract.test.ts`: the `GpgPort` contract bound to a scripted gpg and to a
//! missing gpg.

#[macro_use]
mod support;

use std::sync::Arc;

use gitaverse_adapter_gpg::{GpgCli, GpgCliOptions};
use gitaverse_kernel::ErrorCode;
use gitaverse_testing::FakeEnv;
use gitaverse_testing::process::{ArgvMatcher, FakeProcessSpawner};

use support::Subject;

const FPR: &str = "1C63DF6FD75DB0E8F8C79480DF3335369248B2D5";

fn listing() -> String {
    [
        "sec:u:255:22:DF3335369248B2D5:1792555600:::u:::scSC:::+::ed25519:::0:",
        &format!("fpr:::::::::{FPR}:"),
        "uid:u::::1792555600::H::Contract User <contract@example.org>::::::::::0:",
        "",
    ]
    .join("\n")
}

fn scripted() -> Subject {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(ArgvMatcher::predicate(|s| {
            s.args.first().is_some_and(|a| a == "--version")
        }))
        .stdout("gpg (GnuPG) 2.4.4\n")
        .persist();
    spawner
        .on(ArgvMatcher::predicate(|s| {
            s.args.iter().any(|a| a == "--gen-key")
        }))
        .stdout(format!("[GNUPG:] KEY_CREATED B {FPR}\n"))
        .persist();
    spawner
        .on(ArgvMatcher::predicate(|s| {
            s.args.iter().any(|a| a == "--list-secret-keys")
        }))
        .stdout(listing())
        .persist();
    Subject {
        port: Arc::new(GpgCli::new(
            Arc::new(spawner),
            Arc::new(FakeEnv::new()),
            GpgCliOptions::default(),
        )),
        available: true,
        guard: None,
    }
}

fn not_installed() -> Subject {
    let spawner = FakeProcessSpawner::new();
    spawner
        .on(ArgvMatcher::predicate(|_| true))
        .spawn_error(ErrorCode::NotFound)
        .persist();
    Subject {
        port: Arc::new(GpgCli::new(
            Arc::new(spawner),
            Arc::new(FakeEnv::new()),
            GpgCliOptions::default(),
        )),
        available: false,
        guard: None,
    }
}

gpg_port_contract!(scripted_gpg, [], scripted);
gpg_port_contract!(gpg_not_installed, [], not_installed);
