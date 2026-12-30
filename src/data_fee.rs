//! The data fee of OP Stack networks (Base, Optimism and others): what a transaction pays,
//! on top of its gas, for being published on Ethereum. It is not part of `gas * price`, yet
//! a node refuses a transaction whose sender cannot cover it, so a plan has to set it aside.
//!
//! The network's own predeployed oracle states it. A network without the oracle has no such
//! fee (Arbitrum counts its data in the gas estimate).
use crate::abi::{self, hex_data};
use crate::rpc::rpc_reads;
use num_bigint::BigUint;
use serde_json::json;

/// `GasPriceOracle`, at the same address on every OP Stack network.
pub(crate) const ORACLE: &str = "0x420000000000000000000000000000000000000f";
/// The most bytes a transaction has besides its calldata, unsigned. The oracle adds the
/// signature itself.
const ENVELOPE: usize = 120;
/// The fee follows Ethereum's between the plan and the signature, so twice the quote is set
/// aside, as for the base fee. What is not needed is not charged.
const MARGIN: u32 = 2;
/// The most bits a fee may have, like a fee per gas (`spending`).
const FEE_BITS: u64 = 128;

/// The most a transaction with that many bytes of calldata pays, for each of `sizes`.
pub(crate) async fn quote(
    http: &reqwest::Client,
    endpoint: &str,
    sizes: &[usize],
) -> anyhow::Result<Vec<BigUint>> {
    let calls = sizes
        .iter()
        .map(|size| {
            let size = abi::word_uint(&BigUint::from(size + ENVELOPE))?;
            let data = hex_data(&abi::encode("getL1FeeUpperBound(uint256)", &[size]));
            Ok(("eth_call", json!([{"to": ORACLE, "data": data}, "latest"])))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    rpc_reads(http, endpoint, &calls)
        .await?
        .into_iter()
        .map(|answer| {
            // Without the oracle there is no answer, or an empty one.
            let fee = answer
                .and_then(|answer| abi::one_word(&answer).ok())
                .map_or_default(|word| BigUint::from_bytes_be(&word) * MARGIN);
            anyhow::ensure!(fee.bits() <= FEE_BITS, "fee overflow");
            Ok(fee)
        })
        .collect()
}

/// What a transaction set aside by `quote` is expected to pay.
pub(crate) fn expected(reserved: &BigUint) -> BigUint {
    reserved / MARGIN
}
