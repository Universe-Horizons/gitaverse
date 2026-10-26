//! Binds the credential store suite to a minimal in-memory store, so the suite and the binding
//! macro are exercised in this crate. The reference implementations (`InMemorySessionStore`,
//! `GitCredentialStore`) come with `gitaverse-adapter-credentials` in wave 3.

use std::sync::{Arc, Mutex};

use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{CredentialStorePort, GitCredential};

#[derive(Default)]
struct MiniStore {
    entries: Mutex<Vec<GitCredential>>,
}

fn invalid() -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new("test.credentials.invalid", "invalid credential input"),
    )
}

fn clean(field: &str) -> Result<()> {
    if field.contains(['\n', '\r', '\0']) {
        return Err(invalid());
    }
    Ok(())
}

fn host_ok(host: &str) -> bool {
    !host.is_empty() && !host.contains([' ', '/', '\n'])
}

/// `scheme://[user@]host[/path]` to a credential query.
fn parse(url: &str) -> Result<GitCredential> {
    clean(url)?;
    let (protocol, rest) = url.split_once("://").ok_or_else(invalid)?;
    let authority = rest.split('/').next().unwrap_or_default();
    let (username, host) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user.to_owned()), host),
        None => (None, authority),
    };
    if protocol.is_empty() || !host_ok(host) {
        return Err(invalid());
    }
    Ok(GitCredential {
        protocol: protocol.to_lowercase(),
        host: host.to_lowercase(),
        username,
        ..GitCredential::default()
    })
}

fn validate(credential: &GitCredential) -> Result<()> {
    clean(&credential.protocol)?;
    if !host_ok(&credential.host) {
        return Err(invalid());
    }
    if let Some(username) = &credential.username {
        clean(username)?;
    }
    Ok(())
}

fn same_host(a: &GitCredential, b: &GitCredential) -> bool {
    a.protocol == b.protocol && a.host == b.host
}

impl CredentialStorePort for MiniStore {
    fn fill<'a>(
        &'a self,
        url: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitCredential>>> {
        Box::pin(async move {
            opts.cancel.check()?;
            let wanted = parse(url)?;
            let entries = self.entries.lock().unwrap();
            Ok(entries
                .iter()
                .rev()
                .find(|c| {
                    same_host(c, &wanted)
                        && wanted
                            .username
                            .as_ref()
                            .is_none_or(|u| c.username.as_ref() == Some(u))
                })
                .cloned())
        })
    }

    fn approve<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            opts.cancel.check()?;
            validate(credential)?;
            if credential.username.is_none() || credential.password.is_none() {
                return Err(invalid());
            }
            let mut entries = self.entries.lock().unwrap();
            entries.retain(|c| !(same_host(c, credential) && c.username == credential.username));
            entries.push(credential.clone());
            Ok(())
        })
    }

    fn reject<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            opts.cancel.check()?;
            validate(credential)?;
            self.entries.lock().unwrap().retain(|c| {
                !(same_host(c, credential)
                    && credential
                        .username
                        .as_ref()
                        .is_none_or(|u| c.username.as_ref() == Some(u))
                    && credential
                        .password
                        .as_ref()
                        .is_none_or(|p| c.password.as_ref() == Some(p)))
            });
            Ok(())
        })
    }

    fn forget_all<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            opts.cancel.check()?;
            self.entries.lock().unwrap().clear();
            Ok(())
        })
    }
}

crate::credential_store_contract!(mini_store, async || {
    Arc::new(MiniStore::default()) as Arc<dyn CredentialStorePort>
});

#[test]
fn case_lists_match_the_typescript_suites() {
    use super::{credential_store, hosting_provider, read_engine_smoke};
    assert_eq!(credential_store::CASES.len(), 12);
    assert_eq!(hosting_provider::CASES.len(), 16);
    assert_eq!(read_engine_smoke::CASES.len(), 8);
}

/// The `basic` git-fixtures recipe, as scenario data (port of
/// `read-model/read-engine-smoke.contract.test.ts`).
fn basic() -> crate::read_model::ScenarioData {
    use crate::read_model::{ScenarioBuilder, files};
    ScenarioBuilder::new()
        .commit(
            "a",
            files(&[("README.md", "hello\n"), ("src/index.ts", "export {};\n")]),
        )
        .commit("b", files(&[("README.md", "hello world\n")]))
        .commit("c", files(&[("docs/guide.md", "# Guide\n")]))
        .branch("feature", Some("b"), false)
        .build()
}

crate::read_engine_smoke_contract!(
    in_memory_scenario_builder,
    |scenario: crate::contract::ContractScenarioName| async move {
        assert_eq!(
            scenario,
            crate::contract::ContractScenarioName::Basic,
            "scenario {scenario} is not modelled here"
        );
        let data = super::basic();
        let model = crate::read_model::InMemoryReadModel::new(&data);
        crate::contract::ContractSubject::new(model.engine(), data.repo.clone(), ())
    }
);
