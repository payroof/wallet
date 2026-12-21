//! The payment addresses a Payroof project holds funds on, as its holdings index lists them.
//!
//! The index is how a wallet with millions of payment addresses finds the few that hold
//! something and shows one total per asset, without asking the chain about every address.
//! It is only an index: it lists addresses largest first in bounded pages, and the wallet
//! derives each address itself from the index number, reads its balance from the chain and
//! signs for what the chain says. A row that does not add up is dropped.
use super::api::{Api, HoldingAddress, HoldingTotal};
use crate::derivation::{Deriver, HARDENED};
use crate::send::source::{Candidate, Feed, PageFuture};
use crate::watch_root::WatchRoot;

/// The totals of the project's holdings, or `None` when this credential or server does not
/// serve them (no `holdings` permission, or a server without the index). Any other failure
/// is an error: a network problem is not a reason to read fewer funds.
pub async fn totals(api: &Api, project: &str) -> anyhow::Result<Option<Vec<HoldingTotal>>> {
    match api.holdings(project).await {
        Ok(totals) => Ok(Some(totals)),
        Err(error) => {
            let status = error
                .downcast_ref::<reqwest::Error>()
                .and_then(reqwest::Error::status);
            match status {
                Some(s) if matches!(s.as_u16(), 401 | 403 | 404) => Ok(None),
                _ => Err(error),
            }
        }
    }
}

/// The addresses of one asset, from the index, largest balance first.
pub struct IndexFeed {
    api: Api,
    project: String,
    asset: String,
    deriver: Deriver,
    root: String,
    cursor: Option<String>,
    done: bool,
}

/// How many pages one call may read looking for a usable row, so that a server answering
/// only unusable rows cannot hold the wallet in a loop.
const MAX_EMPTY_PAGES: usize = 5;

impl IndexFeed {
    /// The addresses of `asset` in `project`, under the account's payment `root`.
    pub fn new(api: Api, project: &str, asset: &str, root: &WatchRoot) -> anyhow::Result<Self> {
        root.validate()?;
        Ok(Self {
            api,
            project: project.to_string(),
            asset: asset.to_string(),
            deriver: Deriver::new(&root.key)?,
            root: root.path.clone(),
            cursor: None,
            done: false,
        })
    }

    /// A row as a candidate: the address is derived here, and a row whose address the
    /// derivation does not confirm is dropped.
    fn candidate(&self, item: &HoldingAddress) -> Option<Candidate> {
        let index: u32 = item.index.parse().ok().filter(|i| *i < HARDENED)?;
        if index.to_string() != item.index {
            return None;
        }
        let address = self.deriver.address(index).ok()?;
        if crate::abi::normalize_address(&item.address).ok()? != address {
            return None;
        }
        let payers = item
            .payers
            .iter()
            .map(|p| crate::abi::normalize_address(p))
            .collect::<anyhow::Result<Vec<_>>>()
            .ok()?;
        Some(Candidate {
            path: format!("{}/{index}", self.root),
            address,
            payers,
        })
    }

    async fn page(&mut self, max: usize) -> anyhow::Result<Vec<Candidate>> {
        for _ in 0..MAX_EMPTY_PAGES {
            if self.done {
                break;
            }
            let limit = u32::try_from(max.clamp(1, 1000))?;
            let page = self
                .api
                .holding_addresses(&self.project, &self.asset, limit, self.cursor.as_deref())
                .await?;
            anyhow::ensure!(page.items.len() <= limit as usize, "page above the limit");
            self.done = page.next.is_none();
            anyhow::ensure!(
                page.next.is_none() || page.next != self.cursor,
                "the cursor did not advance"
            );
            self.cursor = page.next;
            let items: Vec<Candidate> = page
                .items
                .iter()
                .filter_map(|item| self.candidate(item))
                .collect();
            if !items.is_empty() {
                return Ok(items);
            }
        }
        Ok(Vec::new())
    }
}

impl Feed for IndexFeed {
    fn largest_first(&self) -> bool {
        true
    }

    fn next(&mut self, max: usize) -> PageFuture<'_> {
        Box::pin(self.page(max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Server;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const ASSET: &str = "eip155:31337/erc20:0x00000000000000000000000000000000000000c3";

    fn address(index: u32) -> String {
        crate::derivation::address(WORDS, "", &format!("m/44'/60'/0'/1/{index}")).unwrap()
    }

    fn api(server: &Server) -> Api {
        Api::new(
            &server.base,
            "prf_test".into(),
            Api::pin(&server.base, true).unwrap(),
            true,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn the_feed_pages_through_the_index_and_trusts_no_row_it_cannot_derive() {
        let paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = paths.clone();
        let payer = "0x00000000000000000000000000000000000BAD01";
        let server = Server::start(Arc::new(move |path, _| {
            seen.lock().unwrap().push(path.to_string());
            let item = |index: &str, address: String| {
                json!({"address": address, "index": index, "reference": "ORDER", "balance": "1000",
                       "approximate": false, "payers": [payer]})
            };
            let body = if path.contains("cursor=c1") {
                json!({"items": [item("2", address(2))], "next": null})
            } else {
                json!({"items": [
                    item("5", address(5)),
                    // The index names an address the wallet does not derive at that index.
                    item("7", address(8)),
                    // An index that is not a canonical number.
                    item("07", address(7)),
                    item("x", address(7)),
                ], "next": "c1"})
            };
            (200, body)
        }));
        let root = crate::derivation::watch(WORDS, "", 0).unwrap();
        let mut feed = IndexFeed::new(api(&server), "shop", ASSET, &root).unwrap();
        assert!(feed.largest_first());
        let first = feed.next(4).await.unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].path, "m/44'/60'/0'/1/5");
        assert_eq!(first[0].address, address(5));
        // Payers are normalized to lowercase for screening.
        assert_eq!(first[0].payers, [payer.to_lowercase()]);
        let second = feed.next(4).await.unwrap();
        assert_eq!(second[0].path, "m/44'/60'/0'/1/2");
        assert_eq!(feed.next(4).await.unwrap().len(), 0);
        let paths = paths.lock().unwrap().clone();
        // Bounded pages, the asset as one escaped segment, the cursor of the page before.
        assert_eq!(
            paths[0],
            "/v1/projects/shop/holdings/eip155:31337%2Ferc20:0x00000000000000000000000000000000000000c3/addresses?limit=4"
        );
        assert!(paths[1].ends_with("addresses?limit=4&cursor=c1"));
        assert_eq!(paths.len(), 2, "nothing is asked after the last page");
        server.finish();
    }

    #[tokio::test]
    async fn a_cursor_that_does_not_advance_stops_the_walk() {
        let server = Server::start(Arc::new(|_, _| (200, json!({"items": [], "next": "same"}))));
        let root = crate::derivation::watch(WORDS, "", 0).unwrap();
        let mut feed = IndexFeed::new(api(&server), "shop", ASSET, &root).unwrap();
        assert!(feed.next(10).await.is_err());
    }

    #[tokio::test]
    async fn totals_are_read_and_a_server_without_the_index_or_permission_is_told_apart_from_a_failure()
     {
        let status = Arc::new(Mutex::new(200u16));
        let current = status.clone();
        let server = Server::start(Arc::new(move |_, _| {
            let status = *current.lock().unwrap();
            (
                status,
                json!({"assets": [{"chain": "eip155:31337", "asset": ASSET,
                                   "total": "123450000", "addresses": "1532", "height": "99"}]}),
            )
        }));
        let api = api(&server);
        let totals = totals(&api, "shop").await.unwrap().unwrap();
        assert_eq!(totals[0].total, "123450000");
        assert_eq!(totals[0].addresses, "1532");
        for unavailable in [401, 403, 404] {
            *status.lock().unwrap() = unavailable;
            assert!(super::totals(&api, "shop").await.unwrap().is_none());
        }
        *status.lock().unwrap() = 500;
        assert!(super::totals(&api, "shop").await.is_err());
    }
}
