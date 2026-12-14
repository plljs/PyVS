use crate::RemoteError;
use poem_sandbox::NetworkGuard;

pub(crate) fn check_url(
    network_guard: Option<&NetworkGuard>,
    url: &str,
    context: &str,
) -> Result<(), RemoteError> {
    let Some(network_guard) = network_guard else {
        return Ok(());
    };
    network_guard
        .check_url(url)
        .map_err(|error| RemoteError::NetworkDenied {
            domain: reqwest::Url::parse(url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_string))
                .unwrap_or_else(|| format!("{context}: {error}")),
        })
}
