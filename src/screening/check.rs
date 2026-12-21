//! Running the checks: asks the user's RPC node, in batches, whether the payer and the
//! address that received the money are listed, and folds the answers and the local list
//! into one verdict per source.
use super::{AddressList, ChainChecks, Code, Config, Level, ListKind, Reason, Verdict};
use crate::abi::{self, normalize_address};
use crate::ids::{AssetId, ChainId};
use crate::rpc::rpc_many;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use zeroize::Zeroizing;

/// The most addresses whose answers are remembered. Millions of deposit addresses pass
/// through a send; the cache is for the payers they share, and is simply restarted when full.
const CACHE_LIMIT: usize = 50_000;

/// Checks that `signature` is a one-address function such as `isBlacklisted(address)`.
pub(super) fn function_selector(signature: &str) -> anyhow::Result<[u8; 4]> {
    let name = signature
        .strip_suffix("(address)")
        .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .ok_or_else(|| anyhow::anyhow!("a screening function takes one address"))?;
    Ok(abi::selector(&format!("{name}(address)")))
}

/// One source to screen: the address that holds the funds of `asset`, and the addresses
/// known to have paid into it (from Payroof's `from` field, or empty).
#[derive(Clone, Debug)]
pub struct Subject {
    /// The address holding the funds.
    pub address: String,
    /// The asset being collected from it.
    pub asset: AssetId,
    /// Payers recorded for the address, lowercase.
    pub payers: Vec<String>,
}

/// What the chain said about one address. `None`: the check could not answer.
#[derive(Clone)]
struct Findings {
    sanctioned: Option<bool>,
    issuers: Vec<Option<bool>>,
}

struct ActiveIssuer {
    label: String,
    asset: AssetId,
    contract: String,
    function: String,
    present: bool,
}

/// Screens addresses on one chain through one RPC endpoint.
pub struct Screener {
    http: reqwest::Client,
    endpoint: Zeroizing<String>,
    oracle: Option<(String, String, bool)>,
    issuers: Vec<ActiveIssuer>,
    list: AddressList,
    cache: HashMap<String, Findings>,
}

/// An `eth_call` asking `contract` about `address`.
fn question(
    contract: &str,
    function: &str,
    address: &str,
) -> anyhow::Result<(&'static str, Value)> {
    Ok((
        "eth_call",
        json!([{"to": contract, "data": abi::query(function, Some(address))?}, "latest"]),
    ))
}

/// A strict ABI bool: exactly one word that is 0 or 1.
fn decode_bool(value: Option<&Value>) -> Option<bool> {
    let word = abi::one_word(value?).ok()?;
    match (word[..31].iter().all(|b| *b == 0), word[31]) {
        (true, 0) => Some(false),
        (true, 1) => Some(true),
        _ => None,
    }
}

impl Screener {
    /// Prepares the checks of `chain`: confirms each configured contract has code, so a
    /// wrong or missing deployment is reported as unchecked instead of passing everyone.
    pub async fn new(
        http: reqwest::Client,
        endpoint: &str,
        chain: ChainId,
        config: &Config,
        list: AddressList,
    ) -> anyhow::Result<Self> {
        let ChainChecks {
            sanctions_oracle,
            issuers,
        } = config.chain(chain);
        let mut contracts: Vec<String> = Vec::new();
        contracts.extend(sanctions_oracle.iter().map(|o| o.contract.clone()));
        let mut parsed = Vec::new();
        for issuer in &issuers {
            let asset: AssetId = issuer.asset.parse()?;
            contracts.push(asset.contract().unwrap_or_default().to_string());
            parsed.push(asset);
        }
        let calls: Vec<(&str, Value)> = contracts
            .iter()
            .map(|c| ("eth_getCode", json!([c, "latest"])))
            .collect();
        let codes = if calls.is_empty() {
            Vec::new()
        } else {
            rpc_many(&http, endpoint, &calls).await?
        };
        let has_code = |index: usize| {
            codes
                .get(index)
                .and_then(Option::as_ref)
                .and_then(Value::as_str)
                .is_some_and(|code| code.len() > 2)
        };
        let offset = usize::from(sanctions_oracle.is_some());
        Ok(Self {
            http,
            endpoint: Zeroizing::new(endpoint.to_string()),
            oracle: sanctions_oracle.map(|o| (o.contract, o.label, has_code(0))),
            issuers: issuers
                .into_iter()
                .zip(parsed)
                .enumerate()
                .map(|(i, (issuer, asset))| ActiveIssuer {
                    label: issuer.label,
                    contract: asset.contract().unwrap_or_default().to_string(),
                    asset,
                    function: issuer.function,
                    present: has_code(offset + i),
                })
                .collect(),
            list,
            cache: HashMap::new(),
        })
    }

    /// Asks the chain about every address not asked about yet.
    async fn ask(&mut self, addresses: &BTreeSet<String>) -> anyhow::Result<()> {
        if self.cache.len() + addresses.len() > CACHE_LIMIT {
            self.cache.clear();
        }
        let fresh: Vec<&String> = addresses
            .iter()
            .filter(|a| !self.cache.contains_key(*a))
            .collect();
        let mut calls = Vec::new();
        for address in &fresh {
            if let Some((contract, _, true)) = &self.oracle {
                calls.push(question(contract, "isSanctioned(address)", address)?);
            }
            for issuer in self.issuers.iter().filter(|i| i.present) {
                calls.push(question(&issuer.contract, &issuer.function, address)?);
            }
        }
        let mut answers = if calls.is_empty() {
            Vec::new().into_iter()
        } else {
            rpc_many(&self.http, &self.endpoint, &calls)
                .await?
                .into_iter()
        };
        let mut found = Vec::with_capacity(fresh.len());
        for address in &fresh {
            let sanctioned = match &self.oracle {
                Some((_, _, true)) => decode_bool(answers.next().flatten().as_ref()),
                _ => None,
            };
            let issuers = self
                .issuers
                .iter()
                .map(|i| {
                    i.present
                        .then(|| decode_bool(answers.next().flatten().as_ref()))
                        .flatten()
                })
                .collect();
            found.push((
                (*address).clone(),
                Findings {
                    sanctioned,
                    issuers,
                },
            ));
        }
        self.cache.extend(found);
        Ok(())
    }

    /// One verdict per subject, in order.
    pub async fn screen(&mut self, subjects: &[Subject]) -> anyhow::Result<Vec<Verdict>> {
        let mut addresses = BTreeSet::new();
        for subject in subjects {
            addresses.insert(normalize_address(&subject.address)?);
            for payer in &subject.payers {
                addresses.insert(normalize_address(payer)?);
            }
        }
        self.ask(&addresses).await?;
        subjects
            .iter()
            .map(|subject| self.verdict(subject))
            .collect()
    }

    fn verdict(&self, subject: &Subject) -> anyhow::Result<Verdict> {
        let receiver = normalize_address(&subject.address)?;
        let mut reasons = Vec::new();
        let mut parties = vec![(receiver.clone(), true)];
        for payer in &subject.payers {
            parties.push((normalize_address(payer)?, false));
        }
        for (address, is_receiver) in parties {
            let mut found = Vec::new();
            let findings = self.cache.get(&address);
            let reason = |code, level, source: &str| Reason {
                code,
                level,
                address: address.clone(),
                source: source.to_string(),
            };
            if let (
                Some((_, label, _)),
                Some(Findings {
                    sanctioned: Some(true),
                    ..
                }),
            ) = (&self.oracle, findings)
            {
                found.push(reason(Code::Sanctioned, Level::Blocked, label));
            }
            for (index, issuer) in self.issuers.iter().enumerate() {
                if findings.and_then(|f| f.issuers.get(index)) != Some(&Some(true)) {
                    continue;
                }
                match (issuer.asset == subject.asset, is_receiver) {
                    (true, true) => {
                        found.push(reason(Code::ReceiverFrozen, Level::Blocked, &issuer.label));
                    }
                    (true, false) => {
                        found.push(reason(
                            Code::IssuerBlacklisted,
                            Level::Blocked,
                            &issuer.label,
                        ));
                    }
                    (false, _) => found.push(reason(
                        Code::OtherIssuerBlacklisted,
                        Level::Flagged,
                        &issuer.label,
                    )),
                }
            }
            match self.list.get(&address) {
                Some(entry) if entry.kind == ListKind::Deny => {
                    found.push(reason(Code::LocalDeny, Level::Blocked, "local deny list"));
                }
                Some(_) => {
                    // Trusted by the user: a mere flag is let through, a hard hit is not.
                    for reason in &mut found {
                        if reason.level == Level::Flagged {
                            reason.level = Level::Clean;
                        }
                    }
                    found.push(reason(Code::LocalAllow, Level::Clean, "local allow list"));
                }
                None => {}
            }
            reasons.extend(found);
        }
        if subject.payers.is_empty() {
            reasons.push(Reason {
                code: Code::PayerUnknown,
                level: Level::Clean,
                address: receiver.clone(),
                source: "no payer recorded".into(),
            });
        }
        let mut unchecked: Vec<&str> = Vec::new();
        if let Some((_, label, false)) = &self.oracle {
            unchecked.push(label);
        }
        unchecked.extend(
            self.issuers
                .iter()
                .filter(|i| !i.present)
                .map(|i| i.label.as_str()),
        );
        reasons.extend(unchecked.into_iter().map(|source| Reason {
            code: Code::Unchecked,
            level: Level::Clean,
            address: receiver.clone(),
            source: format!("{source} (not deployed on this chain)"),
        }));
        Ok(Verdict::from_reasons(reasons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Server;
    use std::sync::Arc;

    const ORACLE: &str = "0x40c57923924b5c5c5455c48d93317139addac8fb";
    const USDC: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
    const USDT: &str = "0xdac17f958d2ee523a2206206994597c13d831ec7";
    const RECEIVER: &str = "0x00000000000000000000000000000000000000a1";
    const GOOD_PAYER: &str = "0x00000000000000000000000000000000000000b1";
    const SANCTIONED: &str = "0x00000000000000000000000000000000000000b2";
    const USDC_BLOCKED: &str = "0x00000000000000000000000000000000000000b3";
    const USDT_BLOCKED: &str = "0x00000000000000000000000000000000000000b4";

    fn yes() -> Value {
        json!(format!("0x{:064x}", 1))
    }
    fn no() -> Value {
        json!(format!("0x{:064x}", 0))
    }

    /// A node where the oracle and both issuers exist and list a few addresses.
    fn node(missing: &'static [&'static str]) -> Server {
        Server::start(Arc::new(move |_, body| {
            let one = |call: &Value| -> Value {
                let params = &call["params"];
                if call["method"] == "eth_getCode" {
                    let c = params[0].as_str().unwrap();
                    json!(if missing.contains(&c) { "0x" } else { "0x6001" })
                } else {
                    let to = params[0]["to"].as_str().unwrap();
                    let data = params[0]["data"].as_str().unwrap();
                    let listed = |a: &str| data.ends_with(&a[2..]);
                    let hit = match to {
                        ORACLE => listed(SANCTIONED),
                        USDC => listed(USDC_BLOCKED),
                        USDT => listed(USDT_BLOCKED),
                        _ => false,
                    };
                    if hit { yes() } else { no() }
                }
            };
            let wrap = |call: &Value| json!({"jsonrpc":"2.0","id":call["id"],"result":one(call)});
            let answer = match body {
                Value::Array(calls) => Value::Array(calls.iter().map(wrap).collect()),
                call => wrap(call),
            };
            (200, answer)
        }))
    }

    async fn screen(server: &Server, list: &AddressList, subjects: &[Subject]) -> Vec<Verdict> {
        let http = crate::http::client().unwrap();
        let mut screener = Screener::new(
            http,
            &server.base,
            "eip155:1".parse().unwrap(),
            &Config::embedded().unwrap(),
            list.clone(),
        )
        .await
        .unwrap();
        screener.screen(subjects).await.unwrap()
    }

    fn subject(address: &str, asset: &str, payers: &[&str]) -> Subject {
        Subject {
            address: address.into(),
            asset: format!("eip155:1/erc20:{asset}").parse().unwrap(),
            payers: payers.iter().map(ToString::to_string).collect(),
        }
    }

    #[tokio::test]
    async fn payers_and_receivers_are_judged_by_what_the_chain_says() {
        let server = node(&[]);
        let list = AddressList::default();
        let verdicts = screen(
            &server,
            &list,
            &[
                subject(RECEIVER, USDC, &[GOOD_PAYER]),
                subject(RECEIVER, USDC, &[SANCTIONED]),
                subject(RECEIVER, USDC, &[USDC_BLOCKED]),
                subject(RECEIVER, USDC, &[USDT_BLOCKED]),
                subject(USDC_BLOCKED, USDC, &[GOOD_PAYER]),
                subject(RECEIVER, USDC, &[]),
            ],
        )
        .await;
        assert_eq!(verdicts[0].level, Level::Clean);
        assert_eq!(verdicts[0].reasons.len(), 0);
        assert_eq!(verdicts[1].level, Level::Blocked);
        assert_eq!(verdicts[1].reasons[0].code, Code::Sanctioned);
        assert_eq!(verdicts[2].reasons[0].code, Code::IssuerBlacklisted);
        // Another issuer's freeze is a flag, not a block.
        assert_eq!(verdicts[3].level, Level::Flagged);
        assert_eq!(verdicts[3].reasons[0].code, Code::OtherIssuerBlacklisted);
        // A frozen receiving address cannot be swept and cannot be overridden.
        assert_eq!(verdicts[4].level, Level::Blocked);
        assert_eq!(verdicts[4].reasons[0].code, Code::ReceiverFrozen);
        assert!(!verdicts[4].overridable);
        assert!(verdicts[3].overridable);
        // No payer: still clean, with a note.
        assert_eq!(verdicts[5].level, Level::Clean);
        assert_eq!(verdicts[5].reasons[0].code, Code::PayerUnknown);
    }

    #[tokio::test]
    async fn the_local_list_denies_and_allows_but_never_overrules_the_chain() {
        let server = node(&[]);
        let mut list = AddressList::default();
        list.set(GOOD_PAYER, ListKind::Deny, "chargeback").unwrap();
        list.set(USDT_BLOCKED, ListKind::Allow, "known customer")
            .unwrap();
        list.set(SANCTIONED, ListKind::Allow, "mistake").unwrap();
        let verdicts = screen(
            &server,
            &list,
            &[
                subject(RECEIVER, USDC, &[GOOD_PAYER]),
                subject(RECEIVER, USDC, &[USDT_BLOCKED]),
                subject(RECEIVER, USDC, &[SANCTIONED]),
            ],
        )
        .await;
        assert_eq!(verdicts[0].level, Level::Blocked);
        assert_eq!(verdicts[0].reasons[0].code, Code::LocalDeny);
        assert_eq!(verdicts[1].level, Level::Clean);
        assert!(
            verdicts[1]
                .reasons
                .iter()
                .any(|r| r.code == Code::LocalAllow)
        );
        assert_eq!(verdicts[2].level, Level::Blocked);
    }

    #[tokio::test]
    async fn a_check_without_a_deployment_is_reported_not_passed_silently() {
        let server = node(&[ORACLE]);
        let verdicts = screen(
            &server,
            &AddressList::default(),
            &[subject(RECEIVER, USDC, &[SANCTIONED])],
        )
        .await;
        assert_eq!(verdicts[0].level, Level::Clean);
        assert!(
            verdicts[0]
                .reasons
                .iter()
                .any(|r| r.code == Code::Unchecked && r.source.contains("Chainalysis"))
        );
    }

    #[test]
    fn only_one_address_functions_are_accepted() {
        assert!(function_selector("isBlacklisted(address)").is_ok());
        for bad in [
            "isBlacklisted()",
            "(address)",
            "a b(address)",
            "f(address,uint256)",
        ] {
            assert!(function_selector(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn bools_decode_strictly() {
        assert_eq!(decode_bool(Some(&yes())), Some(true));
        assert_eq!(decode_bool(Some(&no())), Some(false));
        assert_eq!(decode_bool(Some(&json!(format!("0x{:064x}", 2)))), None);
        assert_eq!(decode_bool(Some(&json!("0x"))), None);
        assert_eq!(decode_bool(None), None);
    }
}
