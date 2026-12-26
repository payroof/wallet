use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[derive(Default, Serialize, Deserialize)]
pub struct Projects {
    used: BTreeSet<u32>,
    pub visible: Vec<Project>,
    /// Accounts whose payment addresses were ever registered with a server, or may have
    /// been: they are never registered again. `None` only in a file of 0.4.1, until
    /// [`Projects::migrate`].
    #[serde(default)]
    payment_used: Option<BTreeSet<u32>>,
}
#[derive(Serialize, Deserialize)]
pub struct Project {
    pub slot: u32,
    pub label: String,
    /// The account's own addresses (`…'/0/<index>`), a few and chosen by the user. The
    /// payment addresses a project hands out are not listed here.
    pub paths: BTreeSet<String>,
    /// How far 0.4.1 had read the account's payment feed. Read to migrate, never written.
    #[serde(default, rename = "payments", skip_serializing)]
    legacy_feed: Option<LegacyFeed>,
}

#[derive(Deserialize)]
struct LegacyFeed {
    #[serde(default)]
    source: String,
    #[serde(default)]
    next_index: u32,
}
impl Projects {
    pub fn add(&mut self, label: String, exact: Option<u32>) -> anyhow::Result<u32> {
        let slot = if let Some(s) = exact {
            s
        } else {
            let mut s = 0;
            while self.used.contains(&s) || self.payment_used(s) {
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
            legacy_feed: None,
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
    /// Takes over a file of 0.4.1: accounts that had read a payment feed, and deleted
    /// ones (of which nothing but the slot is left), count as registered.
    pub fn migrate(&mut self) {
        let mut registered = match self.payment_used.take() {
            Some(set) => set,
            None => self
                .used
                .iter()
                .copied()
                .filter(|slot| !self.visible.iter().any(|p| p.slot == *slot))
                .collect(),
        };
        for project in &mut self.visible {
            if let Some(feed) = project.legacy_feed.take()
                && (!feed.source.is_empty() || feed.next_index > 0)
            {
                registered.insert(project.slot);
            }
        }
        self.payment_used = Some(registered);
    }
    /// Whether the account's payment addresses count as registered.
    pub fn payment_used(&self, slot: u32) -> bool {
        self.payment_used
            .as_ref()
            .is_some_and(|s| s.contains(&slot))
    }
    pub fn set_payment_used(&mut self, slot: u32, used: bool) {
        let set = self.payment_used.get_or_insert_default();
        if used {
            set.insert(slot);
        } else {
            set.remove(&slot);
        }
    }
    /// The lowest slot no account ever had, for a fresh one.
    pub fn next_unused(&self, taken: impl Fn(u32) -> bool) -> u32 {
        (0..u32::MAX)
            .find(|s| !self.used.contains(s) && !self.payment_used(*s) && !taken(*s))
            .unwrap_or(0)
    }
    /// Whether the account at `slot` is on the list.
    pub fn is_visible(&self, slot: u32) -> bool {
        self.visible.iter().any(|p| p.slot == slot)
    }
    fn project(&self, slot: u32) -> anyhow::Result<&Project> {
        self.visible
            .iter()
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
    fn a_file_of_0_4_1_keeps_its_accounts_and_counts_used_payment_roots() {
        let stored = r#"{"used":[0,1,2,3],"visible":[
            {"slot":0,"label":"Synced","paths":["m/44'/60'/0'/0/0"],
             "payments":{"source":"https://api.example#shop","all_cursor":"c","confirmed_cursor":null,"next_index":4}},
            {"slot":1,"label":"Fresh","paths":[],
             "payments":{"source":"","all_cursor":null,"confirmed_cursor":null,"next_index":0}},
            {"slot":3,"label":"Read","paths":[],
             "payments":{"source":"","all_cursor":null,"confirmed_cursor":null,"next_index":9}}]}"#;
        let mut p: Projects = serde_json::from_str(stored).unwrap();
        p.migrate();
        let used: Vec<bool> = (0..5).map(|s| p.payment_used(s)).collect();
        // Slot 2 was deleted: nothing tells whether it was registered.
        assert_eq!(used, [true, false, true, true, false]);
        assert_eq!(p.visible.len(), 3);
        assert_eq!(p.own_paths(0).unwrap(), ["m/44'/60'/0'/0/0"]);
        let written = serde_json::to_string(&p).unwrap();
        assert!(!written.contains("cursor"), "{written}");
        let mut again: Projects = serde_json::from_str(&written).unwrap();
        again.remove(1).unwrap();
        again.migrate();
        assert!(
            !again.payment_used(1),
            "a migrated file is not migrated again"
        );
        assert_eq!(again.next_unused(|slot| slot == 4), 5);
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
