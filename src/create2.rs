//! CREATE2 deposit addresses: the terms, the addresses and the factory's `sweep` call.
//! Every formula is the one of the deposit contracts (`contracts.md` of the Payroof
//! repository). The embedded creation code and the factory address are part of every
//! address: changing either changes where money is looked for.
use crate::abi::{self, ZERO_ADDRESS, address_bytes, keccak};
use hmac::{Hmac, KeyInit, Mac};
use num_bigint::BigUint;
use sha2::Sha256;
use std::sync::LazyLock;

/// The one deposit factory this version knows: the same address on every chain, deployed
/// through the deterministic deployment proxy.
pub const DEPLOYED_FACTORY: &str = "0x614f5c0e496c08820d5e4db852f812429b8fe333";
const FACTORY_RUNTIME_HASH: &str =
    "0x278f4f53a94372f9d01f6d82754773e69e6c063a9c66f6d0cdbe4061322e7bc8";
/// The highest fee a deposit contract accepts.
pub const MAX_FEE_BPS: u16 = 500;
/// Parts of a whole a fee rate is given in.
const BPS: u32 = 10_000;
/// Separates the deposit salts from any other use of a namespace.
const SALT_DOMAIN: &[u8] = b"payroof.deposit.v1";
/// What the namespace of an account is an HMAC of.
const NAMESPACE_DOMAIN: &[u8] = b"payroof.namespace.v1";
const SWEEP: &str = "sweep((address,address,uint256),bytes32,address,uint256[])";

static CREATION: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let text = include_str!("../assets/deposit.creation.hex").trim();
    hex::decode(text.strip_prefix("0x").unwrap_or(text))
        .expect("the embedded creation code is hex, as the vector tests check")
});

/// Hash of the deposit creation code without its arguments: what a factory's
/// `DEPOSIT_CODE_HASH` must be.
pub fn deposit_code_hash() -> [u8; 32] {
    keccak(&CREATION)
}

/// Verify the implementation, not just a getter. Runtime code may exceed the ABI reply limit.
pub(crate) fn matches_factory(runtime: &str) -> bool {
    runtime
        .strip_prefix("0x")
        .filter(|digits| digits.len() <= 2 * 24_576)
        .and_then(|digits| hex::decode(digits).ok())
        .is_some_and(|bytes| abi::hex_data(&keccak(&bytes)) == FACTORY_RUNTIME_HASH)
}

/// What a deposit's address commits to besides the namespace and the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terms {
    /// Receives the money and is the only one who can sweep. Lowercase.
    pub merchant: String,
    /// Receives the fee; none exactly when the fee is zero.
    pub fee_recipient: Option<String>,
    pub fee_bps: u16,
}

impl Terms {
    /// The terms without a fee.
    pub fn free(merchant: &str) -> Self {
        Self {
            merchant: merchant.to_string(),
            fee_recipient: None,
            fee_bps: 0,
        }
    }

    /// The contract's own rules.
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            abi::normalize_address(&self.merchant)? != ZERO_ADDRESS
                && self.fee_bps <= MAX_FEE_BPS
                && (self.fee_bps == 0) == self.fee_recipient.is_none()
                && self
                    .fee_recipient
                    .as_ref()
                    .is_none_or(|r| { abi::normalize_address(r).is_ok_and(|r| r != ZERO_ADDRESS) }),
            "invalid deposit terms"
        );
        Ok(())
    }

    /// `merchant, feeRecipient, feeBps` as 32-byte words.
    fn words(&self) -> anyhow::Result<[[u8; 32]; 3]> {
        self.validate()?;
        Ok([
            abi::word_address(&self.merchant)?,
            abi::word_address(self.fee_recipient.as_deref().unwrap_or(ZERO_ADDRESS))?,
            abi::word_uint(&BigUint::from(self.fee_bps))?,
        ])
    }

    /// Hash of the init code: the creation code followed by the terms.
    pub fn init_code_hash(&self) -> anyhow::Result<[u8; 32]> {
        let mut code = CREATION.clone();
        for word in self.words()? {
            code.extend_from_slice(&word);
        }
        Ok(keccak(&code))
    }

    /// The fee a sweep takes from `amount`, rounded down as the contract does.
    pub fn fee_of(&self, amount: &BigUint) -> BigUint {
        amount * self.fee_bps / BPS
    }
}

/// The salt of deposit `index`.
pub fn salt(namespace: &[u8; 32], index: u32) -> [u8; 32] {
    let mut data = Vec::with_capacity(96);
    data.extend_from_slice(&keccak(SALT_DOMAIN));
    data.extend_from_slice(namespace);
    let mut word = [0u8; 32];
    word[28..].copy_from_slice(&index.to_be_bytes());
    data.extend_from_slice(&word);
    keccak(&data)
}

/// The lowercase address of deposit `index`.
pub fn address(
    factory: &str,
    namespace: &[u8; 32],
    init_code_hash: &[u8; 32],
    index: u32,
) -> anyhow::Result<String> {
    let mut data = Vec::with_capacity(85);
    data.push(0xff);
    data.extend_from_slice(&address_bytes(factory)?);
    data.extend_from_slice(&salt(namespace, index));
    data.extend_from_slice(init_code_hash);
    Ok(format!("0x{}", hex::encode(&keccak(&data)[12..])))
}

/// The account's deposit namespace: `HMAC-SHA256(BIP-85 entropy, "payroof.namespace.v1")`.
pub fn namespace(mnemonic: &str, passphrase: &str, slot: u32) -> anyhow::Result<[u8; 32]> {
    let entropy = crate::derivation::bip85_entropy(mnemonic, passphrase, slot)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&*entropy)
        .map_err(|_| anyhow::anyhow!("invalid key material"))?;
    mac.update(NAMESPACE_DOMAIN);
    Ok(mac.finalize().into_bytes().into())
}

/// The account's merchant address, lowercase.
pub fn merchant(mnemonic: &str, passphrase: &str, slot: u32) -> anyhow::Result<String> {
    crate::derivation::address(
        mnemonic,
        passphrase,
        &crate::derivation::merchant_path(slot)?,
    )
}

/// Calldata of `sweep(terms, namespace, asset, indexes)`. The zero address as `asset` is
/// the native coin.
pub fn sweep_call(
    terms: &Terms,
    namespace: &[u8; 32],
    asset: &str,
    indexes: &[u32],
) -> anyhow::Result<Vec<u8>> {
    let mut words = terms.words()?.to_vec();
    words.push(*namespace);
    words.push(abi::word_address(asset)?);
    // The only dynamic argument: its offset counts the six head words.
    words.push(abi::word_uint(&BigUint::from(6u8 * 32))?);
    words.push(abi::word_uint(&BigUint::from(indexes.len()))?);
    for index in indexes {
        words.push(abi::word_uint(&BigUint::from(*index))?);
    }
    Ok(abi::encode(SWEEP, &words))
}

/// What a sweep did with one address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Empty,
    Swept,
    /// Swept; the fee stays on the address for its recipient.
    FeeDeferred,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swept {
    pub status: Status,
    /// Sent to the merchant (a token that charges for transfers delivers less).
    pub net: BigUint,
    pub fee: BigUint,
}

/// Decodes the answer of `sweep` for `count` addresses: the per-address results and what
/// the merchant's balance grew by.
pub fn decode_sweep(bytes: &[u8], count: usize) -> anyhow::Result<(Vec<Swept>, BigUint)> {
    anyhow::ensure!(
        bytes.len() == (3 + 3 * count) * 32,
        "unexpected sweep answer"
    );
    let words: Vec<BigUint> = bytes.chunks(32).map(BigUint::from_bytes_be).collect();
    anyhow::ensure!(
        words[0] == BigUint::from(64u8) && words[2] == BigUint::from(count),
        "unexpected sweep answer"
    );
    let results = words[3..]
        .chunks(3)
        .map(|result| {
            let status = match u8::try_from(&result[0]) {
                Ok(0) => Status::Empty,
                Ok(1) => Status::Swept,
                Ok(2) => Status::FeeDeferred,
                Ok(3) => Status::Failed,
                _ => anyhow::bail!("unknown sweep status"),
            };
            Ok(Swept {
                status,
                net: result[1].clone(),
                fee: result[2].clone(),
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok((results, words[1].clone()))
}

#[cfg(test)]
mod tests;
