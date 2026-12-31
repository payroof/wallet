//! Where candidate payment addresses come from. A feed hands them out in bounded pages and
//! never holds them all: a project with millions of payment addresses is walked, not loaded.
use crate::derivation::{HARDENED, payment_root};
use crate::xpub::Xpub;
use std::future::Future;
use std::pin::Pin;

/// A payment address to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Derivation path of the address (`m/44'/60'/{slot}'/1/{index}`), needed to sign.
    pub path: String,
    /// Lowercase `0x` address.
    pub address: String,
    /// Addresses known to have paid into it, if the feed knows.
    pub payers: Vec<String>,
    /// The amount all of whose payers are listed. Below the balance, or none, the payers
    /// are not checked, which is not the same as clean.
    pub paid: Option<num_bigint::BigUint>,
}

/// A page in flight.
pub type PageFuture<'a> = Pin<Box<dyn Future<Output = anyhow::Result<Vec<Candidate>>> + Send + 'a>>;

/// A walk over candidate payment addresses.
pub trait Feed: Send {
    /// Whether the feed hands out the largest balances first, so that a send needing only
    /// part of the funds can stop early. A feed that does not must be read to its end.
    fn largest_first(&self) -> bool;

    /// The next at most `max` candidates; an empty page means the feed is exhausted.
    fn next(&mut self, max: usize) -> PageFuture<'_>;

    /// The addresses at the paths `named` that hold some of the network's coin, then the at
    /// most `max` believed to hold the most, whatever they hold of the asset: they can pay gas
    /// for the others. Does not move the walk. A feed that knows no balances names none; those
    /// it walks past are noticed all the same.
    fn coin_holders(&self, _max: usize, _named: &[String]) -> anyhow::Result<Vec<Candidate>> {
        Ok(Vec::new())
    }
}

/// The payment addresses of an account, derived from its public key in index order.
/// Needs no secret, no server and stores nothing but its position.
pub struct DerivedRange {
    xpub: Xpub,
    root: String,
    next: u32,
}

impl DerivedRange {
    /// A walk over the children of `xpub`, the payment key of the account `slot`, from
    /// index `start`.
    pub fn new(xpub: Xpub, slot: u32, start: u32) -> anyhow::Result<Self> {
        Ok(Self {
            xpub,
            root: payment_root(slot)?,
            next: start,
        })
    }

    fn take(&mut self, max: usize) -> anyhow::Result<Vec<Candidate>> {
        let mut page = Vec::new();
        while page.len() < max && self.next < HARDENED {
            page.push(Candidate {
                path: format!("{}/{}", self.root, self.next),
                address: self.xpub.address(self.next)?,
                payers: Vec::new(),
                paid: None,
            });
            self.next += 1;
        }
        Ok(page)
    }
}

impl Feed for DerivedRange {
    fn largest_first(&self) -> bool {
        false
    }

    fn next(&mut self, max: usize) -> PageFuture<'_> {
        Box::pin(std::future::ready(self.take(max)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[tokio::test]
    async fn a_range_is_walked_in_bounded_pages_and_matches_private_derivation() {
        let key = crate::derivation::payment_key(WORDS, "", 0).unwrap();
        let mut range = DerivedRange::new(key, 0, 3).unwrap();
        let first = range.next(3).await.unwrap();
        let second = range.next(2).await.unwrap();
        assert_eq!((first.len(), second.len()), (3, 2));
        assert_eq!(second[1].path, "m/44'/60'/0'/1/7");
        assert_eq!(first[0].path, "m/44'/60'/0'/1/3");
        let private = crate::derivation::address(WORDS, "", &first[0].path).unwrap();
        assert_eq!(first[0].address, private);
        assert!(!range.largest_first());
    }

    #[tokio::test]
    async fn the_range_never_reaches_hardened_indices() {
        let key = crate::derivation::payment_key(WORDS, "", 0).unwrap();
        let mut range = DerivedRange::new(key, 0, HARDENED - 1).unwrap();
        assert_eq!(range.next(10).await.unwrap().len(), 1);
        assert_eq!(range.next(10).await.unwrap().len(), 0);
    }
}
