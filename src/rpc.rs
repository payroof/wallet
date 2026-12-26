//! Minimal JSON-RPC over HTTPS against the user's own node. The node is untrusted: answers
//! are size-capped and parsed strictly, and `check_chain` pins the chain identity before
//! anything is read or signed.
use crate::ids::ChainId;
use num_bigint::BigUint;
use serde_json::{Value, json};

/// The most calls one JSON-RPC batch request carries. Public nodes cap batches (often at
/// 100), so a larger read is split.
pub const BATCH_LIMIT: usize = 100;

/// The node answered a call with an `error` object (for example a reverting `eth_call`).
#[derive(Debug, thiserror::Error)]
#[error("RPC request rejected")]
pub struct Rejected;

/// One call; the node's `error` object is reported only as a rejection.
pub async fn rpc(
    http: &reqwest::Client,
    endpoint: &str,
    method: &str,
    params: Value,
) -> anyhow::Result<Value> {
    let v = crate::http::fetch_json(
        http.post(endpoint)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})),
    )
    .await?;
    if v.get("error").is_some() {
        return Err(Rejected.into());
    }
    Ok(v.get("result")
        .ok_or_else(|| anyhow::anyhow!("missing RPC result"))?
        .clone())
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
    let actual = parse_quantity(&rpc(http, endpoint, "eth_chainId", json!([])).await?)?;
    let expected: ChainId = chain.parse()?;
    anyhow::ensure!(
        BigUint::from(expected.number()) == actual,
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
    let body: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(id, (method, params))| json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
        .collect();
    let answer = crate::http::fetch_json(http.post(endpoint).json(&body)).await?;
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
/// call at a time. A `None` slot is a call the node rejected or answered with null.
pub async fn rpc_many(
    http: &reqwest::Client,
    endpoint: &str,
    calls: &[(&str, Value)],
) -> anyhow::Result<Vec<Option<Value>>> {
    let mut out = Vec::with_capacity(calls.len());
    for chunk in calls.chunks(BATCH_LIMIT) {
        match rpc_batch(http, endpoint, chunk).await {
            Ok(values) => out.extend(values),
            Err(_) => {
                for (method, params) in chunk {
                    out.push(match rpc(http, endpoint, method, params.clone()).await {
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
    let request = |id: usize, (method, params): &(&str, Value)| json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    let mut out = Vec::with_capacity(calls.len());
    for chunk in calls.chunks(BATCH_LIMIT) {
        let body: Vec<Value> = chunk
            .iter()
            .enumerate()
            .map(|(id, call)| request(id, call))
            .collect();
        let batch = crate::http::fetch_json(http.post(endpoint).json(&body))
            .await
            .ok()
            .and_then(|answer| answer.as_array().cloned())
            .filter(|answers| answers.len() == chunk.len());
        let Some(answers) = batch else {
            // A node that refuses batches is read one call at a time.
            for call in chunk {
                let answer =
                    crate::http::fetch_json(http.post(endpoint).json(&request(1, call))).await?;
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
