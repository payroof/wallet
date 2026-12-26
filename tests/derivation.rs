use wallet::derivation;
#[cfg(feature = "payroof")]
use wallet::payroof::recovery;
const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
#[test]
fn evm_vectors_and_watch_match() {
    // The account's own addresses: the standard BIP-44 ones every EVM wallet shows.
    for (path, address) in [
        (
            "m/44'/60'/0'/0/0",
            "0x9858effd232b4033e47d90003d41ec34ecaeda94",
        ),
        (
            "m/44'/60'/0'/0/1",
            "0x6fac4d18c912343bf86fa7049364dd4e424ab9c0",
        ),
        (
            "m/44'/60'/1'/0/0",
            "0x78839f6054d7ed13918bae0473ba31b1ca9d7265",
        ),
    ] {
        assert_eq!(derivation::address(WORDS, "", path).unwrap(), address);
    }
    // Payment addresses: the xpub Payroof gets is branch 1, never the account's own.
    for (slot, index, address) in [
        (0, 0, "0x399db6ed32539fbdf44c3e7678b5b428e378f666"),
        (0, 1, "0x26db4d065800bd118928848e69a1cbf956cff1d0"),
        (1, 0, "0xdb447a90f6d37e92801a3d8e8aa30eebd04061d3"),
    ] {
        let key = derivation::payment_key(WORDS, "", slot).unwrap();
        assert_eq!(key.address(index).unwrap(), address);
        let path = format!("m/44'/60'/{slot}'/1/{index}");
        assert_eq!(derivation::address(WORDS, "", &path).unwrap(), address);
    }
}
#[cfg(feature = "payroof")]
#[test]
fn recovery_vectors() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("vectors/recovery.json")).unwrap();
    for v in vectors.as_array().unwrap() {
        assert_eq!(
            recovery::public(
                v["mnemonic"].as_str().unwrap(),
                "",
                u32::try_from(v["slot"].as_u64().unwrap()).unwrap()
            )
            .unwrap(),
            v["recovery_public_key"].as_str().unwrap()
        );
    }
}
#[test]
fn hidden_slots_are_not_reused() {
    let mut p = wallet::projects::Projects::default();
    let first = p.add("a".into(), None).unwrap();
    p.hide(first);
    assert_eq!(p.add("b".into(), None).unwrap(), first + 1);
}
/// The same vector is in Payroof's tests: both sides must read a key the same way.
#[test]
fn the_payment_key_is_a_standard_xpub() {
    let key = derivation::payment_key(WORDS, "", 0).unwrap();
    assert_eq!(
        key.as_str(),
        "xpub6EF8jXqFeFEW7126UztebWcuL9Kdadq9KUN5a8R7ZB8SufVcQZmoqUNa6gTGVkLYnVLssAZ4XtywXUHV3CER3CBp2F4eqg3zsqEBRgeWWrM"
    );
    assert_eq!(
        key.fingerprint(),
        "sha256:0b5a952d398daae48b30aa19bb43565999a558c9e76249a986b7136182058af4"
    );
}
