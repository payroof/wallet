//! The extended public key of an account's payment branch, `m/44'/60'/{slot}'/1`: all a
//! server or a watch-only device needs to compute the account's payment addresses. It is
//! public but private: whoever has it sees every payment address of the account.
use crate::derivation::HARDENED;
use bip32::{ChildNumber, Prefix, XPub};
use hmac::{Hmac, KeyInit, Mac};
use k256::{
    FieldBytes, ProjectivePoint, PublicKey, Scalar,
    elliptic_curve::{ff::PrimeField, group::Group},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};

/// How deep `m/44'/60'/{slot}'/1` is.
const DEPTH: u8 = 4;
/// The branch below the account.
const BRANCH: ChildNumber = ChildNumber(1);

#[derive(Debug, thiserror::Error)]
pub enum DeriveError {
    #[error("hardened child index")]
    Hardened,
    #[error("invalid bip32 child")]
    InvalidChild,
}

/// A validated `xpub...` of a payment branch, ready to derive many addresses. Stored and
/// sent as its standard text.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Xpub {
    text: String,
    parent: PublicKey,
    parent_bytes: [u8; 33],
    chain_code: [u8; 32],
}

impl Xpub {
    pub(crate) fn new(key: &XPub) -> anyhow::Result<Self> {
        let attrs = key.attrs();
        anyhow::ensure!(
            attrs.depth == DEPTH && attrs.child_number == BRANCH,
            "not the payment key of an account"
        );
        Ok(Self {
            text: key.to_string(Prefix::XPUB),
            parent: PublicKey::from_sec1_bytes(&key.to_bytes())?,
            parent_bytes: key.to_bytes(),
            chain_code: attrs.chain_code,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// What the server shows of the key: `sha256:` and the hex SHA-256 of the chain code
    /// followed by the public key, as in the serialized key.
    pub fn fingerprint(&self) -> String {
        let digest = Sha256::new()
            .chain_update(self.chain_code)
            .chain_update(self.parent_bytes)
            .finalize();
        format!("sha256:{}", hex::encode(digest))
    }

    /// The non-hardened child `index`. Needs no secret.
    pub fn child(&self, index: u32) -> Result<PublicKey, DeriveError> {
        if index >= HARDENED {
            return Err(DeriveError::Hardened);
        }
        let mut mac = Hmac::<Sha512>::new_from_slice(&self.chain_code)
            .map_err(|_| DeriveError::InvalidChild)?;
        mac.update(&self.parent_bytes);
        mac.update(&index.to_be_bytes());
        let i = mac.finalize().into_bytes();
        let il = *i.first_chunk::<32>().ok_or(DeriveError::InvalidChild)?;
        let scalar = Option::<Scalar>::from(Scalar::from_repr(FieldBytes::from(il)))
            .ok_or(DeriveError::InvalidChild)?;
        if bool::from(scalar.is_zero()) {
            return Err(DeriveError::InvalidChild);
        }
        let point =
            ProjectivePoint::GENERATOR * scalar + ProjectivePoint::from(*self.parent.as_affine());
        if bool::from(point.is_identity()) {
            return Err(DeriveError::InvalidChild);
        }
        PublicKey::from_affine(point.to_affine()).map_err(|_| DeriveError::InvalidChild)
    }

    /// The EVM address of child `index`.
    pub fn address(&self, index: u32) -> Result<String, DeriveError> {
        Ok(crate::derivation::evm_address(&self.child(index)?))
    }
}

impl std::str::FromStr for Xpub {
    type Err = anyhow::Error;
    fn from_str(text: &str) -> anyhow::Result<Self> {
        anyhow::ensure!(text.starts_with("xpub"), "not an xpub");
        Self::new(&text.parse()?)
    }
}

impl TryFrom<String> for Xpub {
    type Error = anyhow::Error;
    fn try_from(text: String) -> anyhow::Result<Self> {
        text.parse()
    }
}

impl From<Xpub> for String {
    fn from(key: Xpub) -> Self {
        key.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn only_a_payment_branch_is_an_xpub_and_its_text_round_trips() {
        let key = crate::derivation::payment_key(WORDS, "", 0).unwrap();
        let json = serde_json::to_string(&key).unwrap();
        assert_eq!(json, format!("\"{}\"", key.as_str()));
        let read: Xpub = serde_json::from_str(&json).unwrap();
        assert_eq!(read.address(3).unwrap(), key.address(3).unwrap());
        assert!(matches!(key.child(HARDENED), Err(DeriveError::Hardened)));

        let seed = crate::mnemonic::seed(WORDS, "").unwrap();
        for path in ["m/44'/60'/0'", "m/44'/60'/0'/0", "m/44'/60'/0'/1/1"] {
            let other = bip32::XPrv::derive_from_path(&*seed, &path.parse().unwrap())
                .unwrap()
                .public_key()
                .to_string(Prefix::XPUB);
            assert!(other.parse::<Xpub>().is_err(), "{path}");
        }
        for bad in ["", "xpub", &key.as_str()[..100]] {
            assert!(bad.parse::<Xpub>().is_err(), "{bad}");
        }
    }
}
