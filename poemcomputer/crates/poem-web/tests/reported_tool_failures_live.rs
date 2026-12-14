//! Explicit network smoke checks; normal test runs stay offline and deterministic.

use poem_sandbox::{NetworkGuard, NetworkPermission};
use poem_web::{
    FallbackSearchProvider, HttpFetcher, SearchProvider, WebFetchPreflightConfig, WebFetchRequest,
};
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires public Internet access"]
fn reported_tool_failures_live_default_search_falls_back() {
    let started = Instant::now();
    let provider = FallbackSearchProvider::default_chain_with_network_guard(NetworkGuard::new(
        NetworkPermission::AllowAll,
    ));
    let results = provider.search("Rust programming language", 3).unwrap();
    assert!(!results.is_empty());
    assert!(results.len() <= 3);
    eprintln!(
        "Search returned {} results in {:?}",
        results.len(),
        started.elapsed()
    );
}

#[test]
#[ignore = "requires public Internet access"]
fn reported_tool_failures_live_fetch_survives_domain_service_outage() {
    let response = HttpFetcher::new()
        .with_network_guard(NetworkGuard::new(NetworkPermission::AllowAll))
        .fetch_with_preflight(
            WebFetchRequest {
                url: "https://example.com/".into(),
                timeout: Duration::from_secs(15),
                cancelled: false,
                max_bytes: 64 * 1024,
                max_redirects: 3,
                prompt: None,
            },
            WebFetchPreflightConfig {
                // An unreachable service deterministically exercises fallback.
                domain_info_endpoint: "http://127.0.0.1:1/domain_info".into(),
                timeout: Duration::from_millis(100),
                allow_local_fallback: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(response.status_code, 200);
    assert!(response.markdown.contains("Example Domain"));
    assert!(response.preflight_warning.is_some());
    eprintln!("Fetch returned the page with a visible domain-check warning");
}
