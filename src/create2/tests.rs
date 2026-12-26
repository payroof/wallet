use super::*;
use serde_json::Value;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../tests/vectors/create2.json")).unwrap()
}

fn bytes32(value: &Value) -> [u8; 32] {
    let text = value.as_str().unwrap().strip_prefix("0x").unwrap();
    hex::decode(text).unwrap().try_into().unwrap()
}

#[test]
fn the_shared_vectors_hold() {
    let file = vectors();
    assert_eq!(
        deposit_code_hash(),
        bytes32(&file["deposit_code_hash"]),
        "the embedded creation code"
    );
    assert_eq!(
        DEPLOYED_FACTORY,
        file["deployed_factory"].as_str().unwrap().to_lowercase()
    );
    assert_eq!(file["factory_runtime_hash"], FACTORY_RUNTIME_HASH);
    assert!(!matches_factory("0x"));
    assert!(!matches_factory("0x6000"));
    assert!(!matches_factory("invalid"));
    let factory = file["factory"].as_str().unwrap();
    for v in file["vectors"].as_array().unwrap() {
        let recipient = v["fee_recipient"].as_str().unwrap().to_lowercase();
        let terms = Terms {
            merchant: v["merchant"].as_str().unwrap().to_lowercase(),
            fee_recipient: (recipient != ZERO_ADDRESS).then_some(recipient),
            fee_bps: u16::try_from(v["fee_bps"].as_u64().unwrap()).unwrap(),
        };
        let namespace = bytes32(&v["namespace"]);
        let index = u32::try_from(v["index"].as_u64().unwrap()).unwrap();
        assert_eq!(salt(&namespace, index), bytes32(&v["salt"]));
        let hash = terms.init_code_hash().unwrap();
        assert_eq!(hash, bytes32(&v["init_code_hash"]));
        assert_eq!(
            address(factory, &namespace, &hash, index).unwrap(),
            v["address"].as_str().unwrap().to_lowercase()
        );
    }
}

#[test]
fn the_namespace_and_merchant_of_the_test_mnemonic_are_fixed() {
    // Computed independently: BIP-39 seed, the hardened BIP-85 path, HMAC-SHA512 with
    // "bip-entropy-from-k", its first 32 bytes keying HMAC-SHA256.
    assert_eq!(
        hex::encode(namespace(WORDS, "", 0).unwrap()),
        "81c702028710b4bfdafe994a6ca4159c8e85941aeb6b82818bbafc2673ae29a7"
    );
    assert_eq!(
        hex::encode(namespace(WORDS, "", 1).unwrap()),
        "f30193f373283f0a94a5409b2773bd7b09fdb3062a9608d3d441a7cac51fe8a5"
    );
    assert_eq!(
        merchant(WORDS, "", 0).unwrap(),
        "0x9858effd232b4033e47d90003d41ec34ecaeda94"
    );
}

#[test]
fn terms_the_contract_refuses_are_refused() {
    let merchant = "0x00000000000000000000000000000000000000a1".to_string();
    let recipient = Some("0x00000000000000000000000000000000000000b2".to_string());
    for (fee_recipient, fee_bps) in [
        (None, 1),
        (recipient.clone(), 0),
        (recipient, 501),
        (Some(ZERO_ADDRESS.to_string()), 5),
    ] {
        let terms = Terms {
            merchant: merchant.clone(),
            fee_recipient,
            fee_bps,
        };
        assert!(terms.init_code_hash().is_err(), "{terms:?}");
    }
    assert!(Terms::free(ZERO_ADDRESS).validate().is_err());
}

#[test]
fn a_sweep_is_encoded_and_its_answer_decoded() {
    let terms = Terms::free("0x00000000000000000000000000000000000000a1");
    let call = sweep_call(&terms, &[7; 32], ZERO_ADDRESS, &[3, 9]).unwrap();
    assert_eq!(call.len(), 4 + 9 * 32);
    assert_eq!(&call[..4], abi::selector(SWEEP));
    assert_eq!(call[4 + 5 * 32 + 31], 192);
    assert_eq!(call[4 + 6 * 32 + 31], 2);
    let word = |v: u64| abi::word_uint(&BigUint::from(v)).unwrap();
    let answer: Vec<u8> = [64, 90, 2, 1, 90, 10, 3, 0, 0]
        .into_iter()
        .flat_map(word)
        .collect();
    let (results, received) = decode_sweep(&answer, 2).unwrap();
    assert_eq!(received, BigUint::from(90u8));
    assert_eq!(results[0].status, Status::Swept);
    assert_eq!(results[0].fee, BigUint::from(10u8));
    assert_eq!(results[1].status, Status::Failed);
    assert!(decode_sweep(&answer, 1).is_err());
}
