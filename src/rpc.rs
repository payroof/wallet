//! Minimal JSON-RPC over HTTPS against the user's own node. The node is untrusted: answers
//! are size-capped and parsed strictly, and `check_chain` pins the chain identity before
//! anything is read or signed.
use crate::ids::ChainId;
use num_bigint::BigUint;
use reqwest::{StatusCode, header::RETRY_AFTER};
use serde_json::{Value, json};
use std::time::Duration;

/// The most calls one JSON-RPC batch request carries. Public nodes cap batches (often at
/// 100), so a larger read is split.
pub const BATCH_LIMIT: usize = 100;

/// Seconds to wait before a read is repeated that the node refused with 429 without saying
/// how long to wait. Free nodes allow short bursts, so a large read needs some patience.
const BACKOFF: [u64; 5] = [1, 2, 4, 8, 8];
/// The longest wait a node's `Retry-After` can ask for.
const LONGEST_WAIT: u64 = 10;

/// The node answered a call with an `error` object (for example a reverting `eth_call`).
#[derive(Debug, thiserror::Error)]
#[error("RPC request rejected")]
pub struct Rejected;

/// One call; the node's `error` object is reported only as a rejection. A node that limits the
/// rate is given time, like in the reads of many: such a refusal says nothing was done, so
/// repeating is safe for a signed transaction too.
pub async fn rpc(
    http: &reqwest::Client,
    endpoint: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    result(&read(http, endpoint, &request(1, method, &params)).await?)
}

/// What the node has of a transaction (`eth_getTransactionReceipt`,
/// `eth_getTransactionByHash`), null when it has nothing. Some public nodes answer for a hash
/// they do not know with an error, and with the status 403 (`PublicNode` asks for a token for its
/// archive): that says no more than null does.
pub async fn look_up(
    http: &reqwest::Client,
    endpoint: &str,
    method: &str,
    hash: &str,
) -> anyhow::Result<Value> {
    let response = post(http, endpoint, &request(1, method, &json!([hash]))).await?;
    let status = response.status();
    let refused = status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS;
    match crate::http::bounded_json(response).await {
        Ok(answer) if answer["error"].is_object() && (refused || status.is_success()) => {
            Ok(Value::Null)
        }
        answer if status.is_success() => result(&answer?),
        _ => anyhow::bail!("the node answered {status}"),
    }
}

/// Whether a node that refuses a signed transaction does so because it has it already.
fn already_known(error: &Value) -> bool {
    let message = error["message"].as_str().unwrap_or_default();
    let message = message.to_ascii_lowercase();
    // "unknown transaction type" is a refusal.
    message.starts_with("known transaction")
        || ["already known", "already imported", "already exists"]
            .iter()
            .any(|known| message.contains(known))
}

/// Broadcasts a signed transaction. `None` when the node has it already: that is no refusal,
/// however little it says of a transaction that is not mined.
pub async fn broadcast(
    http: &reqwest::Client,
    endpoint: &str,
    raw: &str,
) -> anyhow::Result<Option<Value>> {
    let body = request(1, "eth_sendRawTransaction", &json!([raw]));
    let answer = read(http, endpoint, &body).await?;
    if already_known(&answer["error"]) {
        return Ok(None);
    }
    result(&answer).map(Some)
}

/// One call without patience: for what is not worth waiting for when the node limits the rate.
pub async fn rpc_once(
    http: &reqwest::Client,
    endpoint: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    result(&crate::http::fetch_json(http.post(endpoint).json(&request(1, method, &params))).await?)
}

/// The body of one call.
fn request(id: usize, method: &str, params: &Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

/// The body of a batch: the id of a call is its position.
fn batch(calls: &[(&str, Value)]) -> Value {
    calls
        .iter()
        .enumerate()
        .map(|(id, (method, params))| request(id, method, params))
        .collect()
}

/// The result in the answer to one call.
fn result(answer: &Value) -> anyhow::Result<Value> {
    if answer.get("error").is_some() {
        return Err(Rejected.into());
    }
    Ok(answer
        .get("result")
        .ok_or_else(|| anyhow::anyhow!("missing RPC result"))?
        .clone())
}

/// Posts a read and takes its answer.
async fn read(http: &reqwest::Client, endpoint: &str, body: &Value) -> anyhow::Result<Value> {
    crate::http::bounded_json(accepted(post(http, endpoint, body).await?)?).await
}

fn accepted(response: reqwest::Response) -> anyhow::Result<reqwest::Response> {
    Ok(response
        .error_for_status()
        .map_err(reqwest::Error::without_url)?)
}

/// Posts a read. While the node answers 429, the read is repeated after the time it asks
/// for in `Retry-After`, or after growing pauses; then the 429 is the answer.
async fn post(
    http: &reqwest::Client,
    endpoint: &str,
    body: &Value,
) -> anyhow::Result<reqwest::Response> {
    let mut pauses = BACKOFF.iter();
    loop {
        let response = http
            .post(endpoint)
            .json(body)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        if response.status() == StatusCode::TOO_MANY_REQUESTS
            && let Some(pause) = pauses.next()
        {
            let asked = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok()?.parse().ok());
            let seconds = asked.unwrap_or(*pause).min(LONGEST_WAIT);
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            continue;
        }
        return Ok(response);
    }
}

/// Whether the node still refuses for its rate limit after all pauses of `read`. Reading the
/// calls of the batch one at a time would only add requests.
fn rate_limited(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .is_some_and(|e| e.status() == Some(StatusCode::TOO_MANY_REQUESTS))
}
/// A `0x` hex quantity of at most 256 bits.
pub fn parse_quantity(value: &Value) -> anyhow::Result<BigUint> {
    let s = value
        .as_str()
        .and_then(|s| s.strip_prefix("0x"))
        .ok_or_else(|| anyhow::anyhow!("invalid RPC integer"))?;
    anyhow::ensure!(!s.is_empty() && s.len() <= 64, "integer overflow");
    BigUint::parse_bytes(s.as_bytes(), 16).ok_or_else(|| anyhow::anyhow!("invalid RPC integer"))
}
/// Fails unless the node reports the expected chain.
pub async fn check_chain(
    http: &reqwest::Client,
    endpoint: &str,
    chain: &str,
) -> anyhow::Result<()> {
    same_chain(&rpc(http, endpoint, "eth_chainId", json!([])).await?, chain)
}

/// The same without patience, to choose between endpoints: one that limits the rate now is
/// not the one to use now.
pub async fn probe_chain(
    http: &reqwest::Client,
    endpoint: &str,
    chain: &str,
) -> anyhow::Result<()> {
    same_chain(
        &rpc_once(http, endpoint, "eth_chainId", json!([])).await?,
        chain,
    )
}

fn same_chain(answer: &Value, chain: &str) -> anyhow::Result<()> {
    let expected: ChainId = chain.parse()?;
    anyhow::ensure!(
        BigUint::from(expected.number()) == parse_quantity(answer)?,
        "RPC chain mismatch"
    );
    Ok(())
}

/// The node did not answer a batch with one answer per call.
#[derive(Debug, thiserror::Error)]
#[error("batch not supported")]
struct BatchUnsupported;

/// Several calls in one request, answered in input order. A node that answers a batch with
/// a single error object, or with answers that do not match the request ids, is refused:
/// `rpc_many` then falls back to single calls. One failed call fails its slot
/// with `None` so a reverting `eth_call` does not hide the others.
pub async fn rpc_batch(
    http: &reqwest::Client,
    endpoint: &str,
    calls: &[(&str, Value)],
) -> anyhow::Result<Vec<Option<Value>>> {
    anyhow::ensure!(
        !calls.is_empty() && calls.len() <= BATCH_LIMIT,
        "invalid batch size"
    );
    let answer = read(http, endpoint, &batch(calls)).await?;
    let answers = answer
        .as_array()
        .filter(|a| a.len() == calls.len())
        .ok_or(BatchUnsupported)?;
    let mut out = vec![None; calls.len()];
    for item in answers {
        let id = item
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|id| usize::try_from(id).ok())
            .filter(|id| *id < calls.len())
            .ok_or_else(|| anyhow::anyhow!("batch answer without a valid id"))?;
        anyhow::ensure!(out[id].is_none(), "duplicate batch answer");
        out[id] = Some(match (item.get("error"), item.get("result")) {
            (None, Some(result)) => result.clone(),
            _ => Value::Null,
        });
    }
    anyhow::ensure!(out.iter().all(Option::is_some), "incomplete batch answer");
    Ok(out
        .into_iter()
        .map(|value| value.filter(|v| !v.is_null()))
        .collect())
}

/// Many calls, batched in chunks of `BATCH_LIMIT`; a node that refuses batches is read one
/// call at a time, and one that limits the rate is given time. A `None` slot is a call the
/// node rejected or answered with null.
pub async fn rpc_many(
    http: &reqwest::Client,
    endpoint: &str,
    calls: &[(&str, Value)],
) -> anyhow::Result<Vec<Option<Value>>> {
    let mut out = Vec::with_capacity(calls.len());
    for chunk in calls.chunks(BATCH_LIMIT) {
        match rpc_batch(http, endpoint, chunk).await {
            Ok(values) => out.extend(values),
            Err(error) if rate_limited(&error) => return Err(error),
            Err(_) => {
                for (method, params) in chunk {
                    let answer = read(http, endpoint, &request(1, method, params)).await?;
                    out.push(match result(&answer) {
                        Ok(value) => Some(value).filter(|v| !v.is_null()),
                        Err(error) if error.is::<Rejected>() => None,
                        Err(error) => return Err(error),
                    });
                }
            }
        }
    }
    Ok(out)
}

/// Whether a node's `error` object says that this call cannot be executed, as opposed to
/// the node or the way to it failing (a rate limit, a missing block, an internal error).
fn execution_error(error: &Value) -> bool {
    // 3 is geth's revert with data, -32015 the execution error of Nethermind and others.
    if matches!(error["code"].as_i64(), Some(3 | -32015)) {
        return true;
    }
    let message = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    [
        "revert",
        "out of gas",
        "invalid opcode",
        "invalid jump",
        "stack underflow",
        "stack overflow",
        "vm execution error",
    ]
    .iter()
    .any(|known| message.contains(known))
}

/// One answer of a read: `None` when the call cannot be executed or the node gives no
/// result for it, an error when the node failed.
fn read_item(answer: &Value) -> anyhow::Result<Option<Value>> {
    match answer.get("error") {
        Some(error) if execution_error(error) => Ok(None),
        Some(_) => Err(Rejected.into()),
        None => Ok(answer.get("result").filter(|v| !v.is_null()).cloned()),
    }
}

/// Many reads that tell a failing read from a failing node: a `None` slot is a call that
/// cannot be executed (reading it again will not help), an error means nothing is known.
pub async fn rpc_reads(
    http: &reqwest::Client,
    endpoint: &str,
    calls: &[(&str, Value)],
) -> anyhow::Result<Vec<Option<Value>>> {
    let mut out = Vec::with_capacity(calls.len());
    for chunk in calls.chunks(BATCH_LIMIT) {
        let answers = match read(http, endpoint, &batch(chunk)).await {
            Err(error) if rate_limited(&error) => return Err(error),
            answer => answer.ok(),
        };
        let answers = answers
            .and_then(|answer| answer.as_array().cloned())
            .filter(|answers| answers.len() == chunk.len());
        let Some(answers) = answers else {
            // A node that refuses batches is read one call at a time.
            for (method, params) in chunk {
                let answer = read(http, endpoint, &request(1, method, params)).await?;
                anyhow::ensure!(answer.is_object(), "invalid RPC answer");
                out.push(read_item(&answer)?);
            }
            continue;
        };
        let mut ordered = vec![None; chunk.len()];
        for answer in &answers {
            let slot = answer["id"]
                .as_u64()
                .and_then(|id| usize::try_from(id).ok())
                .and_then(|id| ordered.get_mut(id))
                .ok_or_else(|| anyhow::anyhow!("batch answer without a valid id"))?;
            anyhow::ensure!(slot.is_none(), "duplicate batch answer");
            *slot = Some(read_item(answer)?);
        }
        for slot in ordered {
            out.push(slot.ok_or_else(|| anyhow::anyhow!("incomplete batch answer"))?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Server;
    use std::sync::{Arc, Mutex};

    /// A node that answers 429 to its first `refusals` requests, and what it was asked.
    fn limited(refusals: usize) -> (Server, Arc<Mutex<Vec<Value>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let server = Server::start(Arc::new(move |_, body| {
            let mut seen = seen.lock().unwrap();
            seen.push(body.clone());
            if seen.len() <= refusals {
                return (429, json!({"error": "slow down"}));
            }
            let answer = |call: &Value| json!({"jsonrpc":"2.0","id":call["id"],"result":"0x1"});
            let answers = match body.as_array() {
                Some(calls) => calls.iter().map(answer).collect(),
                None => answer(body),
            };
            (200, answers)
        }));
        (server, asked)
    }

    #[tokio::test]
    async fn a_rate_limited_batch_is_repeated_whole() {
        let http = crate::http::client().unwrap();
        let calls = vec![("eth_blockNumber", json!([])); 3];
        let (server, asked) = limited(2);
        let one = Some(json!("0x1"));
        assert_eq!(
            rpc_many(&http, &server.base, &calls).await.unwrap(),
            vec![one.clone(); 3]
        );
        assert_eq!(
            rpc_reads(&http, &server.base, &calls).await.unwrap(),
            vec![one; 3]
        );
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 4);
        assert!(asked.iter().all(|body| *body == asked[0]));
        drop(asked);
        server.finish();
    }

    #[tokio::test]
    async fn an_error_for_an_unknown_transaction_is_no_transaction() {
        let http = crate::http::client().unwrap();
        for (status, answer, expected) in [
            (
                403,
                json!({"error": {"code": -32602, "message": "Archive"}}),
                Some(Value::Null),
            ),
            (
                200,
                json!({"error": {"code": -32000, "message": "x"}}),
                Some(Value::Null),
            ),
            (200, json!({"result": null}), Some(Value::Null)),
            (
                200,
                json!({"result": {"status": "0x1"}}),
                Some(json!({"status": "0x1"})),
            ),
            (403, json!({"message": "no access"}), None),
            (
                502,
                json!({"error": {"code": 1, "message": "gateway"}}),
                None,
            ),
        ] {
            let server = Server::start(Arc::new(move |_, _| (status, answer.clone())));
            let found = look_up(&http, &server.base, "eth_getTransactionReceipt", "0x1").await;
            assert_eq!(found.ok(), expected, "{status}");
            server.finish();
        }
    }

    #[tokio::test]
    async fn a_node_that_has_the_transaction_already_did_not_refuse_it() {
        let http = crate::http::client().unwrap();
        for (message, known) in [
            ("already known", true),
            ("AlreadyKnown: already exists", true),
            ("unknown transaction type", false),
            ("nonce too low", false),
        ] {
            let answer = json!({"error": {"code": -32000, "message": message}});
            let server = Server::start(Arc::new(move |_, _| (200, answer.clone())));
            let sent = broadcast(&http, &server.base, "0x02").await;
            assert_eq!(sent.is_ok_and(|hash| hash.is_none()), known, "{message}");
            server.finish();
        }
    }

    #[tokio::test]
    async fn a_rate_limited_call_is_repeated_but_a_probe_moves_on() {
        let http = crate::http::client().unwrap();
        let (server, asked) = limited(2);
        assert!(probe_chain(&http, &server.base, "eip155:1").await.is_err());
        assert_eq!(asked.lock().unwrap().len(), 1);
        check_chain(&http, &server.base, "eip155:1").await.unwrap();
        assert_eq!(asked.lock().unwrap().len(), 3);
        probe_chain(&http, &server.base, "eip155:1").await.unwrap();
        assert!(probe_chain(&http, &server.base, "eip155:2").await.is_err());
        server.finish();
    }

    #[tokio::test]
    async fn a_node_that_stays_rate_limited_is_not_flooded_with_single_calls() {
        let http = crate::http::client().unwrap();
        let calls = vec![("eth_blockNumber", json!([])); 3];
        let (server, asked) = limited(usize::MAX);
        let error = rpc_many(&http, &server.base, &calls).await.unwrap_err();
        assert!(rate_limited(&error));
        let error = rpc_reads(&http, &server.base, &calls).await.unwrap_err();
        assert!(rate_limited(&error));
        assert_eq!(asked.lock().unwrap().len(), 2 * (BACKOFF.len() + 1));
        server.finish();
    }
}
