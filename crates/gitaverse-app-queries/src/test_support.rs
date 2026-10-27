//! Unit-test helpers: columnar batches of commits (the TS `batchOf` and `chain` of
//! `queries/__fixtures__/harness.ts`, also in `gitaverse_application_testing::queries` for the
//! integration tests; unit tests cannot use that crate, see rust-coding-standards.md §13.1).

use gitaverse_domain::{Commit, ObjectFormat, Oid, Signature};
use gitaverse_ports::ColumnarBatch;

use crate::internal::sha256::sha256_hex;

/// A columnar batch of `commits` in the given order.
pub(crate) fn batch_of(commits: &[Commit]) -> ColumnarBatch {
    let mut b = ColumnarBatch::empty(ObjectFormat::Sha1);
    b.count = commits.len();
    let mut parents = 0_u32;
    for c in commits {
        b.oids.extend(c.oid.to_bytes());
        for p in &c.parents {
            b.parent_oids.extend(p.to_bytes());
            parents += 1;
        }
        b.parent_offsets.push(parents);
        b.author_times.push(c.author.time);
        b.author_names.push(c.author.name.clone());
        b.author_emails.push(c.author.email.clone());
        b.subjects.push(c.subject.clone());
        b.is_merge.push(c.parents.len() > 1);
    }
    b
}

/// A linear chain of `n` commits, newest first, with uniformly distributed ids.
pub(crate) fn chain(n: usize) -> Vec<Commit> {
    let id = |i: i64| Oid::parse(&sha256_hex(&format!("commit {i}"))[..40]).unwrap();
    (0..n)
        .rev()
        .map(|i| {
            let i = i64::try_from(i).unwrap();
            let sig = Signature {
                name: format!("A{}", i % 7),
                email: format!("a{}@x.org", i % 7),
                time: 1_700_000_000 + i,
                offset_minutes: 0,
            };
            Commit {
                oid: id(i),
                tree: id(-1),
                parents: if i == 0 { Vec::new() } else { vec![id(i - 1)] },
                author: sig.clone(),
                committer: sig,
                subject: format!("c{i}"),
                body: String::new(),
                signature: None,
                trailers: None,
            }
        })
        .collect()
}

/// A session core over the in-memory read model of `data` (unit tests of session-keyed helpers;
/// the service tests use real sessions in `tests/`).
pub(crate) fn core_of(
    data: &gitaverse_testing::read_model::ScenarioData,
) -> gitaverse_app_session::SessionCore {
    use std::sync::Arc;

    use gitaverse_app_session::{
        GenerationClock, RepoLock, RepoLockDeps, SessionCaches, SessionCachesOptions, SessionCore,
        SessionCoreInit, SessionVisibility,
    };
    use gitaverse_kernel::{ByteBudget, NoopMetrics};
    use gitaverse_ports::{GitEngine, NoopDisposer};
    use gitaverse_testing::FakeClock;
    use gitaverse_testing::read_model::InMemoryReadModel;

    let model = InMemoryReadModel::new(data);
    let info = data.repo.clone();
    let generations = Arc::new(GenerationClock::new());
    let budget = ByteBudget::new(1 << 20);
    let caches = Arc::new(SessionCaches::new(
        Arc::clone(&generations),
        &budget.reserve("s", 1),
        SessionCachesOptions::default(),
    ));
    let lock = Arc::new(RepoLock::new(RepoLockDeps {
        clock: Arc::new(FakeClock::new()),
        metrics: Arc::new(NoopMetrics),
    }));
    SessionCore::new(SessionCoreInit {
        id: info.id.clone(),
        info,
        engine: GitEngine::new(model.engine(), Arc::new(NoopDisposer)),
        lock,
        caches,
        generations,
        visibility: SessionVisibility::Visible,
    })
}
