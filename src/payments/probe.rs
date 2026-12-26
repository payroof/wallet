//! Whether an account's payment addresses were ever used, asked of the chain before the
//! account is registered: a wallet restored from words must not let an empty server hand
//! out addresses it had handed out before.
use super::view::Local;
use crate::create2::{self, Terms};
use crate::derivation::Deriver;
use crate::ids::{AssetId, ChainId};
use crate::rpc::{check_chain, parse_quantity, rpc_many};
use num_bigint::BigUint;
use serde_json::{Value, json};

/// Payment indexes looked at on every chain.
pub const PROBED: u32 = 100;

/// A network to look at.
pub struct Chain {
    pub chain: String,
    /// Resolved RPC endpoint.
    pub endpoint: String,
    /// The assets watched there.
    pub assets: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trace {
    /// Nothing was found anywhere.
    None,
    Found,
}

/// Looks for a balance, nonce or code on the first payment addresses and on the deposit
/// addresses of each of `terms`. An error means unknown, which is not "unused".
pub async fn probe(
    local: &Local,
    chains: &[Chain],
    terms: &[Terms],
    development: bool,
) -> anyhow::Result<Trace> {
    anyhow::ensure!(!chains.is_empty(), "no network to look at");
    let deriver = Deriver::new(&local.watch_root.key)?;
    let mut addresses = Vec::new();
    for index in 0..PROBED {
        addresses.push(deriver.address(index)?);
    }
    for terms in terms {
        let hash = terms.init_code_hash()?;
        for index in 0..PROBED {
            addresses.push(create2::address(
                create2::DEPLOYED_FACTORY,
                &local.namespace,
                &hash,
                index,
            )?);
        }
    }
    let http = crate::http::client()?;
    for chain in chains {
        crate::networks::validate_rpc(&chain.endpoint, development)?;
        check_chain(&http, &chain.endpoint, &chain.chain).await?;
        let id: ChainId = chain.chain.parse()?;
        let mut tokens = Vec::new();
        for asset in &chain.assets {
            let asset: AssetId = asset.parse()?;
            anyhow::ensure!(asset.chain == id, "asset chain mismatch");
            if asset.contract().is_some() {
                tokens.push(asset);
            }
        }
        let mut calls: Vec<(&str, Value)> = Vec::new();
        for address in &addresses {
            calls.push(("eth_getBalance", json!([address, "latest"])));
            calls.push(("eth_getTransactionCount", json!([address, "latest"])));
            calls.push(("eth_getCode", json!([address, "latest"])));
            for token in &tokens {
                calls.push(crate::balance::balance_call(token, address));
            }
        }
        let width = 3 + tokens.len();
        for (at, answer) in rpc_many(&http, &chain.endpoint, &calls)
            .await?
            .into_iter()
            .enumerate()
        {
            let answer = answer.ok_or_else(|| anyhow::anyhow!("a read failed"))?;
            // An empty answer is no code, or a token that is not deployed here.
            let empty = answer.as_str() == Some("0x");
            let used = match at % width {
                2 => !empty,
                0 | 1 => parse_quantity(&answer)? != BigUint::default(),
                _ => !empty && parse_quantity(&answer)? != BigUint::default(),
            };
            if used {
                return Ok(Trace::Found);
            }
        }
    }
    Ok(Trace::None)
}
