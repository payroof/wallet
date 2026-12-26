//! The known paid addresses of a BIP-32 project as the payment sources of a send:
//! largest cached balance first. The engine reads every balance again before planning.
use super::Project;
use crate::send::source::{Candidate, Feed, PageFuture};
use num_bigint::BigUint;

pub struct KnownFeed {
    root: String,
    deriver: crate::derivation::Deriver,
    /// What is left, the next one last.
    left: Vec<(u32, Vec<String>, Option<BigUint>)>,
}

impl KnownFeed {
    /// The known addresses of `project` on the chain of `asset`.
    pub fn new(project: &Project, chain: &str, asset: &str) -> anyhow::Result<Self> {
        let holdings = project.balances.get(asset);
        let findings = project.payers.get(asset);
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
        let left = indexes
            .into_iter()
            .map(|index| {
                let finding = findings.and_then(|f| f.get(&index));
                (
                    index,
                    finding.map_or_default(|f| f.payers.clone()),
                    finding.and_then(super::payers::Finding::accounted),
                )
            })
            .collect();
        Ok(Self {
            root: project.watch_root.path.clone(),
            deriver: crate::derivation::Deriver::new(&project.watch_root.key)?,
            left,
        })
    }

    fn take(&mut self, max: usize) -> anyhow::Result<Vec<Candidate>> {
        let mut page = Vec::new();
        while page.len() < max {
            let Some((index, payers, paid)) = self.left.pop() else {
                break;
            };
            page.push(Candidate {
                path: format!("{}/{index}", self.root),
                address: self.deriver.address(index)?,
                payers,
                paid,
            });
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
    }
}
