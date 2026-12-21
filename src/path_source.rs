//! The payment addresses a Payroof project has handed out, as the wallet knows them.
//!
//! A project can hand out millions of addresses. The wallet never stores them: they are
//! children of the account's payment root, derived from its public watch key on demand
//! (see [`crate::send::source::DerivedRange`]). What it keeps, per account, is
//! constant-size: where the project's feed was read up to.
use serde::{Deserialize, Serialize};

/// Constant-size record of how far an account's payment feed has been read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaymentFeed {
    /// The project this feed belongs to (`origin#project`). Cursors are bound to it, so a
    /// feed of another project starts over.
    source: String,
    /// Opaque cursor of the feed of all allocations.
    all_cursor: Option<String>,
    /// Opaque cursor of the feed of addresses that received confirmed transfers.
    confirmed_cursor: Option<String>,
    /// One past the highest payment index seen: every payment address the project handed
    /// out is below it.
    next_index: u32,
}

/// The longest page of paths accepted from a server.
const MAX_PAGE: usize = 128_000;

pub fn validate_child(root: &str, path: &str) -> anyhow::Result<u32> {
    let prefix = format!("{root}/");
    let index = path
        .strip_prefix(&prefix)
        .ok_or_else(|| anyhow::anyhow!("path outside project"))?;
    let n: u32 = index.parse()?;
    anyhow::ensure!(
        n < crate::derivation::HARDENED && n.to_string() == index,
        "invalid path child"
    );
    Ok(n)
}

impl PaymentFeed {
    /// One past the highest payment index seen so far.
    pub fn next_index(&self) -> u32 {
        self.next_index
    }

    /// Makes this the feed of `source`, starting over if it was another project's.
    pub fn bind(&mut self, source: &str) {
        if self.source != source {
            *self = Self {
                source: source.to_string(),
                ..Self::default()
            };
        }
    }

    /// Where to continue reading `scope` (`all` or `confirmed`), if it was read before.
    pub fn cursor(&self, scope: &str) -> anyhow::Result<Option<&str>> {
        Ok(match scope {
            "all" => self.all_cursor.as_deref(),
            "confirmed" => self.confirmed_cursor.as_deref(),
            _ => anyhow::bail!("invalid feed"),
        })
    }

    /// Takes one page of paths of `scope`. Every line must be an exact, canonical child of
    /// `root`, or nothing changes: a bad page can neither advance the cursor nor the
    /// index. Returns how many paths lie beyond what was known before.
    pub fn apply(
        &mut self,
        source: &str,
        root: &str,
        scope: &str,
        page: &str,
        cursor: String,
    ) -> anyhow::Result<u32> {
        anyhow::ensure!(self.source == source, "feed belongs to another project");
        anyhow::ensure!(page.len() <= MAX_PAGE, "invalid feed");
        self.cursor(scope)?;
        let mut next = self.next_index;
        let mut added = 0u32;
        for path in page.lines() {
            let index = validate_child(root, path)?;
            if index >= self.next_index {
                added += 1;
            }
            next = next.max(index + 1);
        }
        if scope == "all" {
            self.all_cursor = Some(cursor);
        } else {
            self.confirmed_cursor = Some(cursor);
        }
        self.next_index = next;
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_children() {
        let r = "m/44'/60'/7'/1";
        assert_eq!(validate_child(r, &format!("{r}/77")).unwrap(), 77);
        for p in [
            "m/44'/60'/8'/1/77",
            "m/44'/60'/7'/0/77",
            "m/44'/60'/7'/1/77/1",
            "m/44'/60'/7'/1/00",
        ] {
            assert!(validate_child(r, p).is_err());
        }
    }
}
