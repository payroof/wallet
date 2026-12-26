//! The document that carries a project's payment data to another device, or keeps it as a
//! backup: everything needed to compute its addresses and sweep them. No secret and no
//! token. An import is checked exactly like an answer of the server.
use super::runs::Runs;
use super::view::{
    AddressSource, ChainInfo, Deposits, Local, ProjectMode, ProjectView, TermsRange,
};
use super::{Book, Project};
use crate::xpub::Xpub;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The document's format name.
pub const FORMAT: &str = "payroof-wallet-payments";
const VERSION: u32 = 2;
const MAX_DOCUMENT: usize = 32 << 20;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    pub format: String,
    pub version: u32,
    pub origin: String,
    pub id: String,
    pub name: String,
    pub slot: u32,
    pub address_source: Source,
    pub next_address_index: u32,
    pub chains: Vec<ChainInfo>,
    pub known: BTreeMap<String, Runs>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// Like the API's `address_source`, with the `xpub` itself: another device computes the
/// addresses from it.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Bip32 { xpub: Xpub },
    Create2(Deposits),
}

/// The ranges as the API lists them.
fn terms(project: &Project) -> impl Iterator<Item = TermsRange> {
    project.ranges.iter().map(|r| TermsRange {
        chain: r.chain.clone(),
        from_index: r.from_index,
        factory: r.factory.clone(),
        init_code_hash: r.init_code_hash.clone(),
        fee_recipient: r.fee_recipient.clone(),
        fee_bps: r.fee_bps.into(),
    })
}

pub fn export(project: &Project) -> anyhow::Result<Document> {
    let mode = project
        .mode
        .ok_or_else(|| anyhow::anyhow!("this project was never verified"))?;
    Ok(Document {
        format: FORMAT.into(),
        version: VERSION,
        origin: project.origin.clone(),
        id: project.id.clone(),
        name: project.name.clone(),
        slot: project.slot,
        address_source: match mode {
            ProjectMode::Bip32 => Source::Bip32 {
                xpub: project.xpub.clone(),
            },
            ProjectMode::Create2 => Source::Create2(Deposits {
                namespace: project.namespace.clone(),
                merchant: project.merchant.clone(),
                terms: terms(project).collect(),
            }),
        },
        next_address_index: project.next_address_index,
        chains: project.chains.clone(),
        known: project.known.clone(),
        cursor: project.cursor.clone(),
    })
}

pub fn parse(text: &str) -> anyhow::Result<Document> {
    anyhow::ensure!(text.len() <= MAX_DOCUMENT, "document too large");
    let document: Document = serde_json::from_str(text)?;
    anyhow::ensure!(
        document.format == FORMAT && document.version == VERSION,
        "not a payment data export"
    );
    Ok(document)
}

/// The project the document describes, merged with what the book holds of the account.
/// Refused unless its key, namespace and recipient are the ones this wallet derives.
pub fn import(
    book: &Book,
    document: &Document,
    local: &Local,
    development: bool,
) -> anyhow::Result<Project> {
    anyhow::ensure!(document.slot == local.slot, "another account");
    let origin = crate::networks::api_origin(&document.origin, development)?;
    let mut project = match book.of_slot(document.slot) {
        Some(held) => {
            anyhow::ensure!(
                held.id.is_empty() || held.id == document.id,
                "the account has another project"
            );
            held.clone()
        }
        None => Project::new(document.slot, &origin, local),
    };
    let address_source = match &document.address_source {
        Source::Bip32 { xpub } => AddressSource::Bip32 {
            fingerprint: xpub.fingerprint(),
        },
        Source::Create2(deposits) => {
            let mut deposits = deposits.clone();
            // An old export may lack terms opened since: what is stored stays.
            for held in terms(&project) {
                let listed = deposits
                    .terms
                    .iter()
                    .any(|t| t.chain == held.chain && t.from_index == held.from_index);
                if !listed {
                    deposits.terms.push(held);
                }
            }
            deposits
                .terms
                .sort_by(|a, b| (&a.chain, a.from_index).cmp(&(&b.chain, b.from_index)));
            AddressSource::Create2(deposits)
        }
    };
    let view = ProjectView {
        id: document.id.clone(),
        name: document.name.clone(),
        address_source,
        // An older export knows fewer addresses; that is not the server going back.
        next_address_index: document.next_address_index.max(project.next_address_index),
        chains: if project.chains.is_empty() {
            document.chains.clone()
        } else {
            project.chains.clone()
        },
        quota: project.quota.clone(),
    };
    project
        .adopt(&view, local)
        .map_err(|blocked| anyhow::anyhow!(blocked.reason))?;
    for (chain, runs) in &document.known {
        chain.parse::<crate::ids::ChainId>()?;
        project.known.entry(chain.clone()).or_default().extend(runs);
    }
    if project.cursor.is_none() {
        project.cursor.clone_from(&document.cursor);
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payments::testing::{create2_view, local, range};

    #[test]
    fn an_export_recovers_the_project_and_refuses_another_wallet_or_bad_terms() {
        let local0 = local(0);
        let mut project = Project::new(0, "https://api.example", &local0);
        project
            .adopt(
                &create2_view(0, 7, vec![range(0, "eip155:1", 0, 100)]),
                &local0,
            )
            .unwrap();
        project
            .known
            .entry("eip155:1".into())
            .or_default()
            .insert(4);
        let text = serde_json::to_string(&export(&project).unwrap()).unwrap();
        assert!(!text.contains("prf_") && !text.contains("token"));

        let book = Book::default();
        let document = parse(&text).unwrap();
        let restored = import(&book, &document, &local0, false).unwrap();
        assert_eq!(restored.ranges.len(), 1);
        assert_eq!(restored.next_address_index, 7);
        assert!(restored.known["eip155:1"].contains(4));
        assert_eq!(restored.fee_warnings().len(), 1, "the fee is shown again");

        let mut other = local(1);
        other.slot = 0;
        assert!(import(&book, &document, &other, false).is_err());
        let tampered = text.replace("\"fee_bps\":100", "\"fee_bps\":101");
        assert!(import(&book, &parse(&tampered).unwrap(), &local0, false).is_err());
        assert!(parse(&text.replace(FORMAT, "something")).is_err());

        // An older export keeps the newer terms and index already held.
        let mut held = Book::default();
        let mut newer = project.clone();
        newer
            .adopt(
                &create2_view(
                    0,
                    9,
                    vec![range(0, "eip155:1", 0, 100), range(0, "eip155:1", 7, 0)],
                ),
                &local0,
            )
            .unwrap();
        held.put(newer);
        let merged = import(&held, &document, &local0, false).unwrap();
        assert_eq!((merged.ranges.len(), merged.next_address_index), (2, 9));
    }
}
