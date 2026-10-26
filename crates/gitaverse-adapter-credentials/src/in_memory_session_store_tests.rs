//! Port of `in-memory-session-store.test.ts` and `in-memory-session-store.contract.test.ts`.

use std::time::Duration;

use gitaverse_kernel::{Secret, TimerSource};
use gitaverse_testing::FakeClock;

use super::*;

fn c(host: &str, username: &str, password: &str) -> GitCredential {
    GitCredential {
        protocol: "https".to_owned(),
        host: host.to_owned(),
        username: Some(username.to_owned()),
        password: Some(Secret::new(password)),
        ..GitCredential::default()
    }
}

fn ann() -> GitCredential {
    c("example.org", "ann", "session-pw-ann")
}

fn none() -> CallOptions {
    CallOptions::default()
}

async fn fill(s: &InMemorySessionStore, url: &str) -> Option<GitCredential> {
    s.fill(url, &none()).await.unwrap()
}

#[test]
fn ignores_the_path_credential_use_http_path_false_semantics() {
    smol::block_on(async {
        let s = InMemorySessionStore::new();
        let with_path = GitCredential {
            path: Some("a/b".to_owned()),
            ..ann()
        };
        s.approve(&with_path, &none()).await.unwrap();
        let r = fill(&s, "https://example.org/other/repo").await;
        assert_eq!(r.and_then(|c| c.username).as_deref(), Some("ann"));
    });
}

#[test]
fn fill_returns_the_most_recently_approved_account() {
    smol::block_on(async {
        let s = InMemorySessionStore::new();
        s.approve(&ann(), &none()).await.unwrap();
        s.approve(&c("example.org", "bob", "session-pw-bob"), &none())
            .await
            .unwrap();
        s.approve(&c("example.org", "ann", "session-pw-again"), &none())
            .await
            .unwrap();
        let r = fill(&s, "https://example.org/x").await.unwrap();
        assert_eq!(r.username.as_deref(), Some("ann"));
        assert_eq!(
            r.password.as_ref().map(Secret::expose),
            Some("session-pw-again")
        );
        assert_eq!(s.len(), 2);
    });
}

#[test]
fn reject_with_a_password_only_erases_a_matching_password() {
    smol::block_on(async {
        let s = InMemorySessionStore::new();
        s.approve(&c("example.org", "ann", "session-pw-current"), &none())
            .await
            .unwrap();
        s.reject(&c("example.org", "ann", "session-pw-stale"), &none())
            .await
            .unwrap();
        assert_eq!(s.len(), 1);
        s.reject(&c("example.org", "ann", "session-pw-current"), &none())
            .await
            .unwrap();
        assert_eq!(s.len(), 0);
    });
}

#[test]
fn reject_without_username_erases_every_account_of_the_host() {
    smol::block_on(async {
        let s = InMemorySessionStore::new();
        s.approve(&ann(), &none()).await.unwrap();
        s.approve(&c("example.org", "bob", "session-pw-bob"), &none())
            .await
            .unwrap();
        s.approve(&c("other.org", "ann", "session-pw-ann"), &none())
            .await
            .unwrap();
        let host_only = GitCredential {
            protocol: "https".to_owned(),
            host: "example.org".to_owned(),
            ..GitCredential::default()
        };
        s.reject(&host_only, &none()).await.unwrap();
        assert_eq!(s.len(), 1);
    });
}

#[test]
fn drops_credentials_past_password_expiry_utc_when_a_clock_is_given() {
    smol::block_on(async {
        let clock = FakeClock::new();
        let now_seconds = i64::try_from(clock.now().as_secs()).unwrap();
        let s = InMemorySessionStore::with_clock(Arc::new(clock.clone()));
        let expiring = GitCredential {
            password_expiry_utc: Some(now_seconds + 60),
            ..ann()
        };
        s.approve(&expiring, &none()).await.unwrap();
        assert!(s.fill("https://example.org/x", &none()).await.is_ok());
        assert!(fill(&s, "https://example.org/x").await.is_some());
        clock.advance(Duration::from_secs(61));
        assert_eq!(fill(&s, "https://example.org/x").await, None);
        assert_eq!(s.len(), 0);
    });
}

#[test]
fn keeps_expired_credentials_when_there_is_no_clock_expiry_is_advisory() {
    smol::block_on(async {
        let s = InMemorySessionStore::new();
        let expired = GitCredential {
            password_expiry_utc: Some(1),
            ..ann()
        };
        s.approve(&expired, &none()).await.unwrap();
        assert!(fill(&s, "https://example.org/x").await.is_some());
    });
}

#[test]
fn holds_many_credentials() {
    smol::block_on(async {
        let s = InMemorySessionStore::new();
        for i in 0..2000 {
            s.approve(&c(&format!("h{i}.org"), "ann", "session-pw-ann"), &none())
                .await
                .unwrap();
        }
        assert_eq!(s.len(), 2000);
        let r = fill(&s, "https://h1999.org/x").await.unwrap();
        assert_eq!(r.host, "h1999.org");
    });
}

#[test]
fn size_never_exposes_secrets_and_forget_all_empties_the_store() {
    smol::block_on(async {
        let s = InMemorySessionStore::new();
        s.approve(&ann(), &none()).await.unwrap();
        assert!(!format!("{s:?}").contains("session-pw-ann"));
        s.forget_all(&none()).await.unwrap();
        assert_eq!(s.len(), 0);
        assert!(s.is_empty());
    });
}

gitaverse_testing::credential_store_contract!(in_memory_session_store_contract, async || {
    Arc::new(InMemorySessionStore::new()) as Arc<dyn CredentialStorePort>
});
