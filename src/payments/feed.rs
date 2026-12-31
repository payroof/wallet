//! The known paid addresses of a BIP-32 project as the payment sources of a send:
//! largest cached balance first, and those that hold the network's coin, which can pay gas for
//! the others. The engine reads every balance again before planning.
use super::Project;
use crate::ids::ChainId;
use crate::send::source::{Candidate, Feed, PageFuture};
use num_bigint::BigUint;

pub struct KnownFeed {
    root: String,
    xpub: crate::xpub::Xpub,
    /// What is left, the next one last.
    left: Vec<Entry>,
    /// The addresses with a cached balance of the coin, the largest first.
    coin: Vec<Entry>,
}

/// An index, the payers found for it and the amount they account for.
type Entry = (u32, Vec<String>, Option<BigUint>);

impl KnownFeed {
    /// The known addresses of `project` on the chain of `asset`.
    pub fn new(project: &Project, chain: &str, asset: &str) -> anyhow::Result<Self> {
        let holdings = project.balances.get(asset);
        let coin = chain.parse::<ChainId>()?.native().to_string();
        let entry = |index: u32, asset: &str| -> Entry {
            let finding = project.payers.get(asset).and_then(|f| f.get(&index));
            (
                index,
                finding.map_or_default(|f| f.payers.clone()),
                finding.and_then(super::payers::Finding::accounted),
            )
        };
        let cached = |index: u32| holdings.and_then(|h| h.values.get(&index));
        // Deposit contracts have no key: a send cannot draw on them.
        let mut indexes: Vec<u32> = project
            .known
            .get(chain)
            .filter(|_| project.mode == Some(super::view::ProjectMode::Bip32))
            .map_or_default(|k| k.iter().collect());
        // Cached money first (largest first), then never read, then last seen empty.
        indexes.sort_by_cached_key(|index| {
            let read = holdings.is_some_and(|h| h.read.contains(*index));
            std::cmp::Reverse((
                cached(*index).map(|c| c.amount.clone()),
                !read,
                std::cmp::Reverse(*index),
            ))
        });
        indexes.reverse();
        let mut holders: Vec<(u32, &BigUint)> = indexes
            .iter()
            .filter_map(|index| {
                let held = project.balances.get(&coin)?.values.get(index)?;
                Some((*index, &held.amount))
            })
            .collect();
        holders.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(&b.0)));
        let coin = holders
            .into_iter()
            .map(|(index, _)| entry(index, &coin))
            .collect();
        let left = indexes
            .into_iter()
            .map(|index| entry(index, asset))
            .collect();
        Ok(Self {
            root: crate::derivation::payment_root(project.slot)?,
            xpub: project.xpub.clone(),
            left,
            coin,
        })
    }

    fn path(&self, index: u32) -> String {
        format!("{}/{index}", self.root)
    }

    fn candidate(&self, (index, payers, paid): Entry) -> anyhow::Result<Candidate> {
        Ok(Candidate {
            path: self.path(index),
            address: self.xpub.address(index)?,
            payers,
            paid,
        })
    }

    fn take(&mut self, max: usize) -> anyhow::Result<Vec<Candidate>> {
        let mut page = Vec::new();
        while page.len() < max {
            let Some(entry) = self.left.pop() else {
                break;
            };
            page.push(self.candidate(entry)?);
        }
        Ok(page)
    }
}

impl Feed for KnownFeed {
    fn largest_first(&self) -> bool {
        true
    }

    fn next(&mut self, max: usize) -> PageFuture<'_> {
        Box::pin(std::future::ready(self.take(max)))
    }

    fn coin_holders(&self, max: usize, named: &[String]) -> anyhow::Result<Vec<Candidate>> {
        let (chosen, others): (Vec<&Entry>, Vec<&Entry>) = self
            .coin
            .iter()
            .partition(|(index, ..)| named.contains(&self.path(*index)));
        chosen
            .into_iter()
            .chain(others.into_iter().take(max))
            .map(|entry| self.candidate(entry.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payments::check::{Cached, Holdings};
    use crate::payments::testing::{local, view_of};
    use crate::payments::view::ProjectMode;

    #[tokio::test]
    async fn the_largest_cached_balances_come_first_then_the_unread() {
        let local = local(0);
        let mut project = Project::new(0, "https://api.example", &local);
        project
            .adopt(&view_of(0, ProjectMode::Bip32, 10), &local)
            .unwrap();
        let mut known = crate::payments::runs::Runs::default();
        known.insert_range(0, 5);
        project.known.insert("eip155:1".into(), known);
        let mut holdings = Holdings::default();
        for (index, amount) in [(1u32, 5u32), (3, 50)] {
            holdings.read.insert(index);
            holdings.values.insert(
                index,
                Cached {
                    amount: amount.into(),
                    checked_at: 1,
                },
            );
        }
        holdings.read.insert(0);
        let asset = "eip155:1/slip44:60";
        project.balances.insert(asset.into(), holdings);
        let mut feed = KnownFeed::new(&project, "eip155:1", asset).unwrap();
        let order: Vec<String> = feed
            .next(10)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.path.rsplit('/').next().unwrap().to_string())
            .collect();
        assert_eq!(order, ["3", "1", "2", "4", "0"]);
        assert_eq!(feed.next(10).await.unwrap().len(), 0);
        // Of a token nothing is cached, but which addresses can pay its gas is known.
        let token = "eip155:1/erc20:0x00000000000000000000000000000000000000c3";
        let feed = KnownFeed::new(&project, "eip155:1", token).unwrap();
        let paths = |max, named: &[String]| -> Vec<String> {
            let holders = feed.coin_holders(max, named).unwrap();
            holders.into_iter().map(|c| c.path).collect()
        };
        let [small, large] = [1, 3].map(|i| format!("m/44'/60'/0'/1/{i}"));
        assert_eq!(paths(1, &[]), std::slice::from_ref(&large));
        assert_eq!(paths(10, &[]), [large.clone(), small.clone()]);
        // One the user chose is there however little it holds.
        assert_eq!(paths(1, std::slice::from_ref(&small)), [small, large]);
    }
}
