//! PoemAI Web 工具库。
//!
//! 本 crate 重建 WebFetch 和 WebSearch 的 HTTP、HTML、Markdown、sanitize 和 provider 边界。

pub mod error;
pub mod fetch;
pub mod html;
pub mod search;
pub mod url;

pub use error::WebError;
pub use fetch::{
    DomainCheckResult, HttpFetcher, WebFetchPreflightConfig, WebFetchRequest, WebFetchResponse,
    reset_web_fetch_caches_for_test,
};
pub use html::{html_to_markdown, sanitize_html};
pub use search::{
    DuckDuckGoInstantAnswerProvider, DuckDuckGoLiteSearchProvider, FallbackSearchProvider,
    HttpSearchProvider, SearXngProvider, SearchDocument, SearchProvider, SearchResult,
    StaticSearchProvider, UnconfiguredSearchProvider,
};
pub use url::ParsedUrl;

/// Match the TLS backend enabled in Cargo and use the operating system trust store.
fn web_tls_config() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build()
}
