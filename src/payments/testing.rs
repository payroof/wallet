//! Views and values the tests of the payment modules share.
use super::view::{AddressSource, Deposits, Local, ProjectMode, ProjectView, TermsRange};
use crate::create2::{self, Terms};

pub(crate) const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
pub(crate) const FEE_RECIPIENT: &str = "0x00000000000000000000000000000000000000fe";

pub(crate) fn local(slot: u32) -> Local {
    Local::derive(WORDS, "", slot).unwrap()
}

pub(crate) fn view_of(slot: u32, mode: ProjectMode, next: u32) -> ProjectView {
    let local = local(slot);
    ProjectView {
        id: format!("prj_{slot}"),
        name: "shop".into(),
        address_source: match mode {
            ProjectMode::Bip32 => AddressSource::Bip32 {
                fingerprint: local.xpub.fingerprint(),
            },
            ProjectMode::Create2 => AddressSource::Create2(Deposits {
                namespace: local.namespace_hex(),
                merchant: local.merchant.clone(),
                terms: Vec::new(),
            }),
        },
        next_address_index: next,
        chains: vec![],
        quota: None,
    }
}

pub(crate) fn range(slot: u32, chain: &str, from_index: u32, fee_bps: u16) -> TermsRange {
    let terms = Terms {
        merchant: local(slot).merchant,
        fee_recipient: (fee_bps > 0).then(|| FEE_RECIPIENT.to_string()),
        fee_bps,
    };
    TermsRange {
        chain: chain.into(),
        from_index,
        factory: create2::DEPLOYED_FACTORY.into(),
        init_code_hash: format!("0x{}", hex::encode(terms.init_code_hash().unwrap())),
        fee_recipient: terms.fee_recipient,
        fee_bps: fee_bps.into(),
    }
}

pub(crate) fn create2_view(slot: u32, next: u32, terms: Vec<TermsRange>) -> ProjectView {
    let mut view = view_of(slot, ProjectMode::Create2, next);
    let mut chains: Vec<String> = terms.iter().map(|t| t.chain.clone()).collect();
    chains.dedup();
    view.chains = chains
        .into_iter()
        .map(|id| super::view::ChainInfo {
            name: id.clone(),
            id,
            assets: vec![],
        })
        .collect();
    let AddressSource::Create2(deposits) = &mut view.address_source else {
        unreachable!("a create2 view");
    };
    deposits.terms = terms;
    view
}
