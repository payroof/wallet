use super::*;
use crate::payments::testing::{WORDS, create2_view, local, range, view_of};

fn code(view: &ProjectView, stored: Option<&Project>) -> BlockedCode {
    verify(view, &local(0), stored).unwrap_err().code
}

#[test]
fn a_matching_view_of_either_mode_is_accepted() {
    let view = view_of(0, ProjectMode::Bip32, 4);
    assert_eq!(verify(&view, &local(0), None).unwrap().len(), 0);
    let view = create2_view(0, 4, vec![range(0, "eip155:1", 0, 0)]);
    let ranges = verify(&view, &local(0), None).unwrap();
    assert_eq!(ranges.len(), 1);
    assert!(ranges[0].acknowledged, "no fee needs no acknowledgment");
}

#[test]
fn every_wrong_value_blocks() {
    let mut view = view_of(0, ProjectMode::Bip32, 0);
    view.address_source = view_of(1, ProjectMode::Bip32, 0).address_source;
    assert_eq!(code(&view, None), BlockedCode::PaymentKey);

    let base = || create2_view(0, 4, vec![range(0, "eip155:1", 0, 50)]);
    let with = |change: &dyn Fn(&mut Deposits)| {
        let mut view = base();
        let AddressSource::Create2(deposits) = &mut view.address_source else {
            unreachable!("a create2 view");
        };
        change(deposits);
        code(&view, None)
    };
    let other = local(1);
    assert_eq!(
        with(&|c| c.namespace = other.namespace_hex()),
        BlockedCode::Namespace
    );
    assert_eq!(
        with(&|c| c.merchant.clone_from(&other.merchant)),
        BlockedCode::Merchant
    );
    // Terms made for another recipient have another hash.
    let foreign = range(1, "eip155:1", 0, 50).init_code_hash;
    assert_eq!(
        with(&|c| c.terms[0].init_code_hash.clone_from(&foreign)),
        BlockedCode::InitCodeHash
    );
    assert_eq!(
        with(&|c| c.terms[0].factory = "0x000000000000000000000000000000000000fac7".into()),
        BlockedCode::Factory
    );
    assert_eq!(
        with(&|c| c.terms[0].init_code_hash = format!("0x{}", "1".repeat(64))),
        BlockedCode::InitCodeHash
    );
    assert_eq!(
        with(&|c| c.terms[0].fee_recipient = None),
        BlockedCode::FeeTerms
    );
    assert_eq!(with(&|c| c.terms[0].fee_bps = 0), BlockedCode::FeeTerms);
    assert_eq!(with(&|c| c.terms[0].fee_bps = 501), BlockedCode::FeeTerms);
    assert_eq!(
        with(&|c| c.terms[0].from_index = 1),
        BlockedCode::RangeOrder
    );
    assert_eq!(
        with(&|c| c.terms.push(range(0, "eip155:1", 0, 0))),
        BlockedCode::RangeOrder
    );
    let mut view = base();
    view.id = "../x".into();
    assert_eq!(code(&view, None), BlockedCode::InvalidView);
    assert!(Local::derive(WORDS, "", HARDENED).is_err());
}

#[test]
fn stored_ranges_and_the_next_index_only_grow() {
    let mut stored = Project::new(0, "https://api.example", &local(0));
    let first = create2_view(0, 10, vec![range(0, "eip155:1", 0, 0)]);
    stored.adopt(&first, &local(0)).unwrap();

    let mut back = first.clone();
    back.next_address_index = 9;
    assert_eq!(code(&back, Some(&stored)), BlockedCode::IndexDecreased);
    let gone = create2_view(0, 10, vec![range(0, "eip155:2", 0, 0)]);
    assert_eq!(code(&gone, Some(&stored)), BlockedCode::RangeChanged);
    let changed = create2_view(0, 10, vec![range(0, "eip155:1", 0, 10)]);
    assert_eq!(code(&changed, Some(&stored)), BlockedCode::RangeChanged);
    let below = create2_view(
        0,
        12,
        vec![range(0, "eip155:1", 0, 0), range(0, "eip155:1", 5, 100)],
    );
    assert_eq!(code(&below, Some(&stored)), BlockedCode::RangeChanged);
    let mut other = first.clone();
    other.id = "prj_other".into();
    assert_eq!(code(&other, Some(&stored)), BlockedCode::OtherProject);
    assert_eq!(
        code(&view_of(0, ProjectMode::Bip32, 10), Some(&stored)),
        BlockedCode::WrongMode
    );

    // A new range with another fee waits for the owner.
    let newer = create2_view(
        0,
        12,
        vec![range(0, "eip155:1", 0, 0), range(0, "eip155:1", 10, 100)],
    );
    stored.adopt(&newer, &local(0)).unwrap();
    let warnings = stored.fee_warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!((warnings[0].old_fee_bps, warnings[0].fee_bps), (0, 100));
    stored.acknowledge_fees();
    assert_eq!(stored.fee_warnings().len(), 0);
    // The acknowledgment survives the next view.
    stored.adopt(&newer, &local(0)).unwrap();
    assert_eq!(stored.fee_warnings().len(), 0);
}

#[test]
fn the_address_list_is_read_page_by_page_from_the_stored_cursor() {
    let local = local(0);
    let mut project = Project::new(0, "https://api.example", &local);
    let first = [("eip155:1", 0), ("eip155:1", 1), ("eip155:10", 1)];
    assert_eq!(
        project.take_page(None, &first, "a", true).unwrap(),
        (3, true)
    );
    // The stored file keeps the cursor: a restart reads on from it.
    let mut project: Project =
        serde_json::from_str(&serde_json::to_string(&project).unwrap()).unwrap();
    assert_eq!(project.cursor.as_deref(), Some("a"));
    // A page read from an older cursor is dropped.
    assert_eq!(
        project.take_page(None, &first, "a", false).unwrap(),
        (0, true)
    );
    // A refused page moves nothing.
    let bad = [("eip155:1", 5), ("nonsense", 6)];
    assert!(project.take_page(Some("a"), &bad, "b", false).is_err());
    assert_eq!(project.cursor.as_deref(), Some("a"));
    assert_eq!(project.known_count(), 3);
    let second = [("eip155:1", 1), ("eip155:1", 7)];
    assert_eq!(
        project.take_page(Some("a"), &second, "b", false).unwrap(),
        (1, false)
    );
    assert_eq!(project.known_count(), 4);
}
