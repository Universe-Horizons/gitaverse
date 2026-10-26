//! The shared `HostingProviderPort` contract (`gitaverse_testing::contracts::hosting_provider`)
//! against the recorded-payload simulator: port of `contract.test.ts` (the simulator behind a
//! direct `HttpClientPort`, for github.com and GitHub Enterprise Server) and of
//! `contract.int.test.ts` (the simulator mounted on an origin behind a mock HTTP client, TS
//! undici `MockAgent`; here `gitaverse_testing::FakeHttpClient`). No network is used.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(
    clippy::assert_is_empty,
    reason = "`assert!(x.is_empty())` is the plain emptiness assertion of these tests"
)]

mod support;

use std::sync::Arc;

use gitaverse_ports::{HttpClientPort, HttpRequest};
use gitaverse_testing::{
    FakeHttpClient, FakeHttpResponse, HttpMatcher, HttpOutcome, HttpRouteAnswer,
};
use support::simulator::{GithubSimulator, ghes_sim, github_com_sim};
use support::{SimHttp, SubjectOptions, github_subject, sim_request};

fn options(host: &str, base_url: Option<&str>) -> SubjectOptions {
    SubjectOptions {
        host: host.to_owned(),
        base_url: base_url.map(str::to_owned),
    }
}

/// The simulator behind a direct `HttpClientPort` (TS `SimHttp`).
fn direct(sim: GithubSimulator) -> Arc<dyn HttpClientPort> {
    Arc::new(SimHttp::new(Arc::new(sim)))
}

/// TS `mountSimulator`: `sim` answers every request under `origin`; anything else is refused
/// like a disabled network connection.
fn mount(origin: &'static str, sim: GithubSimulator) -> Arc<dyn HttpClientPort> {
    let sim = Arc::new(sim);
    let client = FakeHttpClient::new();
    client.route(
        HttpMatcher::predicate(move |req: &HttpRequest| req.url.starts_with(&format!("{origin}/"))),
        HttpRouteAnswer::from_fn(move |req| {
            let res = sim.handle(&sim_request(req));
            let mut response = FakeHttpResponse::status(res.status).body(res.body);
            for (k, v) in &res.headers {
                response = response.header(k, v);
            }
            HttpOutcome::Response(response)
        }),
    );
    Arc::new(client)
}

// contract.test.ts
gitaverse_testing::hosting_provider_contract!(github_com_simulator, async || {
    github_subject(&direct(github_com_sim()), &options("github.com", None))
});

gitaverse_testing::hosting_provider_contract!(github_enterprise_server_simulator, async || {
    github_subject(&direct(ghes_sim()), &options("ghe.example.com", None))
});

// contract.int.test.ts
gitaverse_testing::hosting_provider_contract!(github_com_mock_agent, async || {
    github_subject(
        &mount("https://api.github.com", github_com_sim()),
        &options("github.com", None),
    )
});

gitaverse_testing::hosting_provider_contract!(ghes_with_base_url_mock_agent, async || {
    github_subject(
        &mount("https://ghe.example.com", ghes_sim()),
        &options("ghe.example.com", Some("https://ghe.example.com")),
    )
});

gitaverse_testing::hosting_provider_contract!(
    ghes_under_a_sub_path_with_api_v3_base_url_mock_agent,
    async || {
        github_subject(
            &mount("https://ghe.example.com", ghes_sim()),
            &options("ghe.example.com", Some("https://ghe.example.com/api/v3/")),
        )
    }
);
