//! Private derivation: the paths of an account and the keys behind them.
use crate::xpub::Xpub;
use bip32::{DerivationPath, XPrv};
use hmac::{Hmac, KeyInit, Mac};
use k256::{PublicKey, elliptic_curve::sec1::ToSec1Point};
use sha2::Sha512;
use sha3::{Digest, Keccak256};
use zeroize::Zeroizing;

/// First hardened BIP-32 index. Account slots and public children stay below it.
pub const HARDENED: u32 = 1 << 31;

pub fn evm_address(pubkey: &PublicKey) -> String {
    let p = pubkey.to_sec1_point(false);
    let hash = Keccak256::digest(&p.as_bytes()[1..]);
    format!("0x{}", hex::encode(&hash[12..]))
}

/// The root of the account's own addresses, `m/44'/60'/{slot}'/0/{index}`, numbered as
/// every EVM wallet numbers them.
pub fn root_path(slot: u32) -> anyhow::Result<String> {
    anyhow::ensure!(slot < HARDENED, "slot exhausted");
    Ok(format!("m/44'/60'/{slot}'/0"))
}
/// The root of the payment addresses a Payroof project hands out,
/// `m/44'/60'/{slot}'/1/{index}`: a branch the account's own addresses never use, so
/// money the merchant receives is never taken for a customer's payment.
pub fn payment_root(slot: u32) -> anyhow::Result<String> {
    anyhow::ensure!(slot < HARDENED, "slot exhausted");
    Ok(format!("m/44'/60'/{slot}'/1"))
}
/// The path of the address that receives and sweeps the money of a deposit project:
/// the account's first own address.
pub fn merchant_path(slot: u32) -> anyhow::Result<String> {
    Ok(format!("{}/0", root_path(slot)?))
}
/// The BIP-85 application path of 32 bytes of entropy, `m/83696968'/128169'/32'/{slot}'`:
/// the account's slot numbers it.
const BIP85_ROOT: &str = "m/83696968'/128169'/32'";
/// The HMAC key BIP-85 prescribes for turning the derived private key into entropy.
const BIP85_HMAC_KEY: &[u8] = b"bip-entropy-from-k";
/// The account's independent BIP-85 entropy, from which its recovery key and its deposit
/// namespace are made. Wiped on drop.
pub(crate) fn bip85_entropy(
    mnemonic: &str,
    passphrase: &str,
    slot: u32,
) -> anyhow::Result<Zeroizing<[u8; 32]>> {
    anyhow::ensure!(slot < HARDENED, "slot exhausted");
    let key = private_key(mnemonic, passphrase, &format!("{BIP85_ROOT}/{slot}'"))?;
    let mut mac = Hmac::<Sha512>::new_from_slice(BIP85_HMAC_KEY)
        .map_err(|_| anyhow::anyhow!("invalid key material"))?;
    mac.update(&*key);
    let full = Zeroizing::new(<[u8; 64]>::from(mac.finalize().into_bytes()));
    let mut entropy = Zeroizing::new([0u8; 32]);
    entropy.copy_from_slice(&full[..32]);
    Ok(entropy)
}
/// The private key at `path` of the wallet, wiped on drop.
pub fn private_key(
    mnemonic: &str,
    passphrase: &str,
    path: &str,
) -> anyhow::Result<Zeroizing<[u8; 32]>> {
    KeyChain::new(mnemonic, passphrase)?.private_key(path)
}
/// The BIP-39 seed of an unlocked wallet, kept to derive many private keys without
/// stretching the mnemonic again for each one (that costs thousands of HMAC rounds).
/// Wiped on drop. Hand it out only to code that signs.
pub struct KeyChain(Zeroizing<[u8; 64]>);

impl KeyChain {
    /// Stretches the mnemonic and passphrase into the seed.
    pub fn new(mnemonic: &str, passphrase: &str) -> anyhow::Result<Self> {
        Ok(Self(crate::mnemonic::seed(mnemonic, passphrase)?))
    }

    /// The private key at `path`, wiped on drop.
    pub fn private_key(&self, path: &str) -> anyhow::Result<Zeroizing<[u8; 32]>> {
        let path: DerivationPath = path.parse()?;
        anyhow::ensure!(path.to_string().split('/').count() <= 12, "path too deep");
        let key = XPrv::derive_from_path(&*self.0, &path)?;
        Ok(Zeroizing::new(key.private_key().to_bytes().into()))
    }
}

/// The public key every payment address of the account follows from.
pub fn payment_key(mnemonic: &str, passphrase: &str, slot: u32) -> anyhow::Result<Xpub> {
    let seed = crate::mnemonic::seed(mnemonic, passphrase)?;
    Xpub::new(&XPrv::derive_from_path(&*seed, &payment_root(slot)?.parse()?)?.public_key())
}
pub fn address(mnemonic: &str, passphrase: &str, path: &str) -> anyhow::Result<String> {
    let k = private_key(mnemonic, passphrase, path)?;
    let signing = k256::ecdsa::SigningKey::from_slice(&*k)?;
    let p: k256::PublicKey = signing.verifying_key().into();
    Ok(evm_address(&p))
}
