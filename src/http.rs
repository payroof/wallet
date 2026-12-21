//! The one HTTP client the crate uses, and bounded reads of what it receives. Redirects and
//! ambient proxies are off, every request has a timeout, and every response is size-capped,
//! because every server (RPC node, indexer, price oracle, Payroof) is untrusted.
use serde_json::Value;
use std::time::Duration;

/// The longest any request may take.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The largest JSON document read from a server.
const MAX_JSON: usize = 256_000;

/// A client without redirects or proxies.
pub fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(TIMEOUT)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}
/// A request whose answer is read as bounded JSON. Transport errors carry no URL,
/// because provider endpoints embed API keys.
pub async fn fetch_json(request: reqwest::RequestBuilder) -> anyhow::Result<Value> {
    let response = request
        .send()
        .await
        .map_err(reqwest::Error::without_url)?
        .error_for_status()
        .map_err(reqwest::Error::without_url)?;
    bounded_json(response).await
}
pub async fn bounded_bytes(mut r: reqwest::Response, max: usize) -> anyhow::Result<Vec<u8>> {
    let mut b = Vec::new();
    while let Some(c) = r.chunk().await.map_err(reqwest::Error::without_url)? {
        anyhow::ensure!(b.len() + c.len() <= max, "response too large");
        b.extend(c);
    }
    Ok(b)
}
pub async fn bounded_json(r: reqwest::Response) -> anyhow::Result<Value> {
    Ok(serde_json::from_slice(&bounded_bytes(r, MAX_JSON).await?)?)
}
