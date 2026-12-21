//! The local, user-editable deny and allow list: addresses with a note, kept as JSON by
//! the host and edited here. Plain address lists (one per line, `#` comments, CSV first
//! column) can be imported.
use crate::abi::normalize_address;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most addresses a list holds. Bounds memory and the size of the stored document.
pub const MAX_ENTRIES: usize = 100_000;
/// The largest text accepted by one import, in bytes.
pub const MAX_IMPORT_BYTES: usize = 8 * 1024 * 1024;
/// The longest note, in characters.
pub const MAX_NOTE: usize = 200;

/// What a list entry says about its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListKind {
    /// Never collect from, or accept money from, this address without an explicit override.
    Deny,
    /// Trusted: a chain check that merely flagged it is let through. A hard on-chain hit
    /// (issuer blacklist, sanctions) still blocks.
    Allow,
}

/// One address on the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListEntry {
    /// Deny or allow.
    pub kind: ListKind,
    /// Why, in the user's words.
    #[serde(default)]
    pub note: String,
}

/// What an import did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// Addresses added or updated.
    pub added: usize,
    /// Lines that were not an address.
    pub invalid: usize,
    /// Addresses not added because the list is full.
    pub dropped: usize,
}

/// One edit of the list, as a host sends it.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    /// Adds or replaces one address.
    Set {
        /// The address.
        address: String,
        /// Deny or allow.
        kind: ListKind,
        /// The user's note.
        note: String,
    },
    /// Removes one address.
    Remove {
        /// The address.
        address: String,
    },
    /// Imports a plain list of addresses.
    Import {
        /// The text: one address per line.
        text: String,
        /// Deny or allow, for every address of the text.
        kind: ListKind,
        /// Note for lines without their own.
        note: String,
    },
}

/// The list, keyed by lowercase address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddressList {
    #[serde(default)]
    entries: BTreeMap<String, ListEntry>,
}

fn clean_note(note: &str) -> String {
    note.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NOTE)
        .collect::<String>()
        .trim()
        .to_string()
}

impl AddressList {
    /// Parses a stored list; empty text is an empty list.
    pub fn from_json(text: &str) -> anyhow::Result<Self> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let list: Self = serde_json::from_str(text)?;
        anyhow::ensure!(list.entries.len() <= MAX_ENTRIES, "list too large");
        for address in list.entries.keys() {
            anyhow::ensure!(
                normalize_address(address).is_ok_and(|a| &a == address),
                "invalid address in list"
            );
        }
        Ok(list)
    }

    /// The document to store.
    pub fn to_json(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string(self)?)
    }

    /// Adds or replaces one address.
    pub fn set(&mut self, address: &str, kind: ListKind, note: &str) -> anyhow::Result<()> {
        let address = normalize_address(address)?;
        anyhow::ensure!(
            self.entries.contains_key(&address) || self.entries.len() < MAX_ENTRIES,
            "list is full"
        );
        self.entries.insert(
            address,
            ListEntry {
                kind,
                note: clean_note(note),
            },
        );
        Ok(())
    }

    /// Removes an address; whether it was there.
    pub fn remove(&mut self, address: &str) -> bool {
        normalize_address(address).is_ok_and(|a| self.entries.remove(&a).is_some())
    }

    /// The entry of an address, if listed.
    pub fn get(&self, address: &str) -> Option<&ListEntry> {
        self.entries.get(&address.to_ascii_lowercase())
    }

    /// Number of listed addresses.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is listed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry in address order, for display.
    pub fn entries(&self) -> impl Iterator<Item = (&String, &ListEntry)> {
        self.entries.iter()
    }

    /// Applies an edit; the report is empty unless it was an import.
    pub fn edit(&mut self, edit: Edit) -> anyhow::Result<ImportReport> {
        match edit {
            Edit::Set {
                address,
                kind,
                note,
            } => self.set(&address, kind, &note)?,
            Edit::Remove { address } => {
                self.remove(&address);
            }
            Edit::Import { text, kind, note } => return self.import(&text, kind, &note),
        }
        Ok(ImportReport::default())
    }

    /// Imports a plain list: one address per line; blank lines and `#` comments are ignored;
    /// a line may be CSV, the first column being the address and the second a note. Every
    /// imported address gets `kind` and, unless the line has its own, `note`.
    pub fn import(
        &mut self,
        text: &str,
        kind: ListKind,
        note: &str,
    ) -> anyhow::Result<ImportReport> {
        anyhow::ensure!(text.len() <= MAX_IMPORT_BYTES, "import too large");
        let mut report = ImportReport::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let mut columns = line.splitn(2, [',', ';', '\t']);
            let first = columns.next().unwrap_or_default().trim().trim_matches('"');
            let line_note = columns.next().map(|n| n.trim().trim_matches('"'));
            let Ok(address) = normalize_address(first) else {
                report.invalid += 1;
                continue;
            };
            let note = line_note.filter(|n| !n.is_empty()).unwrap_or(note);
            if self.set(&address, kind, note).is_ok() {
                report.added += 1;
            } else {
                report.dropped += 1;
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0x00000000000000000000000000000000000000AA";
    const B: &str = "0xffffffffffffffffffffffffffffffffffffffbb";

    #[test]
    fn set_get_remove_and_round_trip() {
        let mut list = AddressList::default();
        list.set(A, ListKind::Deny, "  bad\npayer ").unwrap();
        assert_eq!(list.get(A).unwrap().note, "badpayer");
        assert_eq!(list.get(A).unwrap().kind, ListKind::Deny);
        assert!(list.set("0x12", ListKind::Deny, "").is_err());
        let again = AddressList::from_json(&list.to_json().unwrap()).unwrap();
        assert_eq!(again, list);
        assert!(list.remove(A));
        assert!(!list.remove(A));
        assert!(list.is_empty());
    }

    #[test]
    fn import_reads_plain_and_csv_lines() {
        let mut list = AddressList::default();
        let text = format!(
            "# header\n{A}\n\n{B}, from the 2026 incident # trailing\nnot-an-address\n\"{A}\";quoted\n"
        );
        let report = list.import(&text, ListKind::Deny, "imported").unwrap();
        assert_eq!(
            report,
            ImportReport {
                added: 3,
                invalid: 1,
                dropped: 0
            }
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list.get(B).unwrap().note, "from the 2026 incident");
        assert_eq!(list.get(A).unwrap().note, "quoted");
    }

    #[test]
    fn the_stored_document_is_validated() {
        assert!(AddressList::from_json("").unwrap().is_empty());
        assert!(AddressList::from_json(r#"{"entries":{"0xAA":{"kind":"deny"}}}"#).is_err());
        assert!(AddressList::from_json(r#"{"entries":{},"x":1}"#).is_err());
    }

    #[test]
    fn a_full_list_drops_new_addresses_but_updates_old_ones() {
        let mut list = AddressList::default();
        for i in 0..MAX_ENTRIES {
            list.entries.insert(
                format!("0x{i:040x}"),
                ListEntry {
                    kind: ListKind::Deny,
                    note: String::new(),
                },
            );
        }
        assert!(list.set(B, ListKind::Deny, "").is_err());
        list.set(&format!("0x{:040x}", 5), ListKind::Allow, "ok")
            .unwrap();
        let report = list.import(B, ListKind::Deny, "").unwrap();
        assert_eq!(report.dropped, 1);
    }
}
