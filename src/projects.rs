use crate::path_source::PaymentFeed;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[derive(Default, Serialize, Deserialize)]
pub struct Projects {
    used: BTreeSet<u32>,
    pub visible: Vec<Project>,
}
#[derive(Serialize, Deserialize)]
pub struct Project {
    pub slot: u32,
    pub label: String,
    /// The account's own addresses (`…'/0/<index>`), a few and chosen by the user. The
    /// payment addresses a project hands out are not listed here, however many there are:
    /// only how far their feed was read is kept.
    pub paths: BTreeSet<String>,
    pub payments: PaymentFeed,
}
impl Projects {
    pub fn add(&mut self, label: String, exact: Option<u32>) -> anyhow::Result<u32> {
        let slot = if let Some(s) = exact {
            s
        } else {
            let mut s = 0;
            while self.used.contains(&s) {
                s += 1;
            }
            s
        };
        // An exact slot may restore a deleted (used but hidden) account.
        anyhow::ensure!(
            slot < crate::derivation::HARDENED
                && !self.visible.iter().any(|p| p.slot == slot)
                && (exact.is_some() || !self.used.contains(&slot))
                && valid_label(&label),
            "invalid project"
        );
        self.used.insert(slot);
        self.visible.push(Project {
            slot,
            label,
            paths: BTreeSet::new(),
            payments: PaymentFeed::default(),
        });
        Ok(slot)
    }
    pub fn rename(&mut self, slot: u32, label: String) -> anyhow::Result<()> {
        anyhow::ensure!(valid_label(&label), "invalid label");
        self.visible
            .iter_mut()
            .find(|p| p.slot == slot)
            .ok_or_else(|| anyhow::anyhow!("unknown project"))?
            .label = label;
        Ok(())
    }
    pub fn hide(&mut self, slot: u32) {
        self.visible.retain(|p| p.slot != slot);
    }
    /// Hides a visible project, refusing unknown slots and the last account.
    pub fn remove(&mut self, slot: u32) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.visible.iter().any(|p| p.slot == slot),
            "unknown project"
        );
        anyhow::ensure!(self.visible.len() > 1, "cannot remove the last account");
        self.hide(slot);
        Ok(())
    }
    pub fn add_address(&mut self, slot: u32, exact: Option<u32>) -> anyhow::Result<String> {
        let p = self
            .visible
            .iter_mut()
            .find(|p| p.slot == slot)
            .ok_or_else(|| anyhow::anyhow!("unknown project"))?;
        let root = crate::derivation::root_path(slot)?;
        let mut index = exact.unwrap_or(0);
        if exact.is_none() {
            while p.paths.contains(&format!("{root}/{index}")) {
                index += 1;
            }
        }
        anyhow::ensure!(
            index < crate::derivation::HARDENED,
            "address index exhausted"
        );
        let path = format!("{root}/{index}");
        p.paths.insert(path.clone());
        Ok(path)
    }
}
impl Projects {
    /// The account's own addresses a send may spend from. Its payment addresses are not
    /// listed here: a send reads them through a feed.
    pub fn own_paths(&self, slot: u32) -> anyhow::Result<Vec<String>> {
        Ok(self.project(slot)?.paths.iter().cloned().collect())
    }
    /// The payment feed of the account at `slot`.
    pub fn payments(&self, slot: u32) -> anyhow::Result<&PaymentFeed> {
        Ok(&self.project(slot)?.payments)
    }
    /// The payment feed of the account at `slot`, to read and update.
    pub fn payments_mut(&mut self, slot: u32) -> anyhow::Result<&mut PaymentFeed> {
        Ok(&mut self.project_mut(slot)?.payments)
    }
    fn project(&self, slot: u32) -> anyhow::Result<&Project> {
        self.visible
            .iter()
            .find(|p| p.slot == slot)
            .ok_or_else(|| anyhow::anyhow!("unknown project"))
    }
    fn project_mut(&mut self, slot: u32) -> anyhow::Result<&mut Project> {
        self.visible
            .iter_mut()
            .find(|p| p.slot == slot)
            .ok_or_else(|| anyhow::anyhow!("unknown project"))
    }
}
fn valid_label(label: &str) -> bool {
    (1..=100).contains(&label.chars().count())
}
#[cfg(test)]
mod tests {
    use super::Projects;
    #[test]
    fn exact_slot_restores_a_removed_project_but_auto_skips_it() {
        let mut p = Projects::default();
        assert_eq!(p.add("A".into(), None).unwrap(), 0);
        assert_eq!(p.add("B".into(), None).unwrap(), 1);
        p.remove(0).unwrap();
        assert_eq!(p.add("C".into(), None).unwrap(), 2);
        assert!(p.add("dup".into(), Some(1)).is_err());
        assert_eq!(p.add("A again".into(), Some(0)).unwrap(), 0);
        assert!(p.add("dup".into(), Some(0)).is_err());
    }
    #[test]
    fn payment_addresses_are_never_stored_only_how_far_their_feed_was_read() {
        let mut p = Projects::default();
        p.add("A".into(), Some(3)).unwrap();
        let root = crate::derivation::payment_root(3).unwrap();
        let feed = p.payments_mut(3).unwrap();
        feed.bind("https://api.example#shop");
        let page = (0..200).fold(String::new(), |page, i| page + &format!("{root}/{i}\n"));
        assert_eq!(
            feed.apply("https://api.example#shop", &root, "all", &page, "c1".into())
                .unwrap(),
            200
        );
        assert!(p.visible[0].paths.is_empty());
        let stored = serde_json::to_string(&p).unwrap();
        assert!(!stored.contains(&format!("{root}/")), "{stored}");
        assert_eq!(p.payments(3).unwrap().next_index(), 200);
        assert!(p.payments(9).is_err());
    }
    #[test]
    fn a_send_spends_from_the_accounts_own_addresses_only() {
        let mut p = Projects::default();
        p.add("A".into(), Some(3)).unwrap();
        let first = p.add_address(3, Some(0)).unwrap();
        let second = p.add_address(3, Some(2)).unwrap();
        assert_eq!(p.own_paths(3).unwrap(), [first, second]);
        assert!(p.own_paths(9).is_err());
    }
    #[test]
    fn remove_refuses_unknown_and_last() {
        let mut p = Projects::default();
        p.add("A".into(), None).unwrap();
        assert!(p.remove(0).is_err());
        p.add("B".into(), None).unwrap();
        assert!(p.remove(9).is_err());
        p.remove(0).unwrap();
        assert!(p.remove(1).is_err());
    }
}
