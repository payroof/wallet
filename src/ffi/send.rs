//! Sending through the FFI: the settings and the screening list, the send session (what the
//! account holds, the plan, the user's choices on it), and running a confirmed plan in
//! rounds that a host can interrupt and resume. All decisions are made in `crate::send` and
//! `crate::screening`; this file only holds the session.
use super::{Wallet, WalletError, checked, local_development};
use crate::derivation::KeyChain;
use crate::ids::{AssetId, ChainId};
use crate::screening::{AddressList, Config, ListEdit};
use crate::send::run::{Journal, Run};
use crate::send::source::{DerivedRange, Feed};
use crate::send::view::Filter;
use crate::send::{Edit, Engine, Open, Request, Settings, StepEdit};
use crate::spending::Mode;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

/// What the wallet keeps for sending: the user's settings and list, and the session.
#[derive(Default)]
pub(super) struct State {
    settings: Settings,
    list: AddressList,
    engine: Option<Engine>,
    run: Option<Run>,
    /// The user confirmed the plan the run carries out.
    confirmed: bool,
    /// An address of the wallet that no send ever draws on (`m/44'/60'/<slot>'/2/0`), the
    /// recipient a "how much can I send" question is simulated against.
    probe: Option<String>,
}

impl State {
    /// Forgets the session (the wallet locked). A run in progress lives on in the journal.
    pub(super) fn end(&mut self) {
        self.engine = None;
        self.run = None;
        self.confirmed = false;
        self.probe = None;
    }
}

/// What is stored between runs: the settings and the screening list.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Documents {
    settings: Settings,
    list: AddressList,
}

/// The Payroof project whose holdings index the session may use.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectRef {
    origin: String,
    project: String,
}

/// Prices of the coin and of the asset, in one currency.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prices {
    coin: String,
    asset: String,
}

/// What a send session starts from (`send_open`'s JSON).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenRequest {
    chain: String,
    asset: String,
    decimals: u8,
    slot: u32,
    #[serde(default)]
    payroof: Option<ProjectRef>,
    #[serde(default)]
    prices: Option<Prices>,
}

/// Where the host keeps the state of a run.
#[uniffi::export(with_foreign)]
pub trait SendJournal: Send + Sync {
    /// Stores the state of the run; `false` when it could not be stored.
    fn record(&self, state_json: String) -> bool;
}

struct Bridge(Arc<dyn SendJournal>);

impl Journal for Bridge {
    fn record(&self, state_json: &str) -> bool {
        self.0.record(state_json.to_string())
    }
}

impl Wallet {
    fn lock_inner(&self) -> anyhow::Result<std::sync::MutexGuard<'_, super::Inner>> {
        self.inner
            .lock()
            .map_err(|_| anyhow::anyhow!("state unavailable"))
    }

    /// Takes the engine out for work that waits on the network, so no other call can use it
    /// at the same time and the lock is not held.
    fn take_engine(&self) -> anyhow::Result<Engine> {
        let mut i = self.lock_inner()?;
        i.session.key()?;
        i.send
            .engine
            .take()
            .ok_or_else(|| anyhow::anyhow!("no send in progress"))
    }

    /// Puts the engine back, unless the wallet was locked meanwhile.
    fn return_engine(&self, engine: Engine) {
        if let Ok(mut i) = self.inner.lock()
            && i.session.key().is_ok()
            && i.send.engine.is_none()
        {
            i.send.engine = Some(engine);
        }
    }

    fn with_engine<T>(
        &self,
        f: impl FnOnce(&mut Engine) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let mut i = self.lock_inner()?;
        i.session.key()?;
        let engine = i
            .send
            .engine
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("no send in progress"))?;
        f(engine)
    }

    /// The feed of the account's payment addresses: the project's holdings index when it
    /// serves one, else the derived range read to its gap limit.
    async fn payment_feed(
        &self,
        request: &OpenRequest,
        root: &crate::watch_root::WatchRoot,
    ) -> anyhow::Result<Box<dyn Feed>> {
        if let Some(project) = &request.payroof {
            let api = self.connected(&project.origin, &project.project)?;
            if crate::payroof::holdings::totals(&api, &project.project)
                .await?
                .is_some()
            {
                return Ok(Box::new(crate::payroof::holdings::IndexFeed::new(
                    self.connected(&project.origin, &project.project)?,
                    &project.project,
                    &request.asset,
                    root,
                )?));
            }
        }
        Ok(Box::new(DerivedRange::new(root, 0)?))
    }
}

#[uniffi::export]
impl Wallet {
    /// Loads what `send_documents` returned earlier (empty text is the defaults).
    pub fn send_load(&self, document_json: String) -> Result<(), WalletError> {
        checked((|| {
            let documents: Documents = if document_json.trim().is_empty() {
                Documents::default()
            } else {
                serde_json::from_str(&document_json)?
            };
            documents.settings.validate()?;
            let mut i = self.lock_inner()?;
            i.send.settings = documents.settings;
            i.send.list = documents.list;
            Ok(())
        })())
    }

    /// The documents to store: `{"settings": …, "list": …}`.
    pub fn send_documents(&self) -> Result<String, WalletError> {
        checked((|| {
            let i = self.lock_inner()?;
            Ok(json!({"settings": i.send.settings, "list": i.send.list}).to_string())
        })())
    }

    /// The send settings as JSON.
    pub fn send_settings(&self) -> Result<String, WalletError> {
        checked((|| self.lock_inner()?.send.settings.to_json())())
    }

    /// Applies one settings edit (see `send::Edit`) and returns the new settings.
    pub fn send_edit(&self, edit_json: String) -> Result<String, WalletError> {
        checked((|| {
            let edit: Edit = serde_json::from_str(&edit_json)?;
            let mut i = self.lock_inner()?;
            i.send.settings.edit(edit)?;
            let settings = i.send.settings.clone();
            if let Some(engine) = &mut i.send.engine {
                engine.set_settings(settings);
            }
            i.send.settings.to_json()
        })())
    }

    /// Applies one screening-list edit and returns `{"report": …, "count": …}`.
    pub fn screening_edit(&self, edit_json: String) -> Result<String, WalletError> {
        checked((|| {
            let edit: ListEdit = serde_json::from_str(&edit_json)?;
            let mut i = self.lock_inner()?;
            let report = i.send.list.edit(edit)?;
            Ok(json!({"report": report, "count": i.send.list.len()}).to_string())
        })())
    }

    /// The screening list's entries: `[{"address", "kind", "note"}]`.
    pub fn screening_entries(&self) -> Result<String, WalletError> {
        checked((|| {
            let i = self.lock_inner()?;
            let entries: Vec<_> = i
                .send
                .list
                .entries()
                .map(|(address, e)| json!({"address": address, "kind": e.kind, "note": e.note}))
                .collect();
            Ok(serde_json::to_string(&entries)?)
        })())
    }

    /// What the on-chain checks cover on `chain`: `{"note", "oracle", "issuers"}`.
    pub fn screening_coverage(&self, chain: String) -> Result<String, WalletError> {
        checked((|| {
            let config = Config::embedded()?;
            let checks = config.chain(chain.parse::<ChainId>()?);
            Ok(
                json!({"note": config.note(), "oracle": checks.sanctions_oracle,
                      "issuers": checks.issuers})
                .to_string(),
            )
        })())
    }

    /// What the account's payment addresses hold, one total per asset, from the project's
    /// holdings index: `{"assets": [{"chain", "asset", "total", "addresses", "height"}]}`.
    /// `{"assets": null}` when the project serves no index to this device. The totals are
    /// the index's: they are shown, never signed for.
    pub fn holdings(&self, origin: String, project: String) -> Result<String, WalletError> {
        checked((|| {
            let api = self.connected(&origin, &project)?;
            let totals = crate::runtime()?
                .block_on(crate::payroof::holdings::totals(&api, &project))?
                .map(|totals| {
                    totals
                        .into_iter()
                        .map(|t| {
                            json!({"chain": t.chain, "asset": t.asset, "total": t.total,
                                   "addresses": t.addresses, "height": t.height})
                        })
                        .collect::<Vec<_>>()
                });
            Ok(json!({"assets": totals}).to_string())
        })())
    }

    /// Opens a send of one asset from one account. `request_json` is
    /// `{"chain", "asset", "decimals", "slot", "payroof"?: {"origin", "project"},
    /// "prices"?: {"coin", "asset"}}`. With a connected project that serves its holdings
    /// index, the account's payment addresses are read from it; otherwise they are read
    /// from the account's own derivation up to the gap limit. Returns `{"source":
    /// "index"|"local"}`. Nothing is read from the chain beyond its identity.
    pub fn send_open(
        &self,
        endpoint: String,
        request_json: String,
        legacy: bool,
    ) -> Result<String, WalletError> {
        checked((|| {
            let request: OpenRequest = serde_json::from_str(&request_json)?;
            let chain: ChainId = request.chain.parse()?;
            let asset: AssetId = request.asset.parse()?;
            let secrets = self.secrets()?;
            let root = crate::derivation::watch(&secrets.words, &secrets.passphrase, request.slot)?;
            let probe = crate::derivation::address(
                &secrets.words,
                &secrets.passphrase,
                &format!("m/44'/60'/{}'/2/0", request.slot),
            )?;
            drop(secrets);
            let paths = self.lock_inner()?.projects.own_paths(request.slot)?;
            let (endpoint, addresses) = self.request(&endpoint, &request.chain, &paths)?;
            let (settings, list) = {
                let i = self.lock_inner()?;
                (i.send.settings.clone(), i.send.list.clone())
            };
            let runtime = crate::runtime()?;
            let feed = runtime.block_on(self.payment_feed(&request, &root))?;
            let source = if feed.largest_first() {
                "index"
            } else {
                "local"
            };
            let engine = runtime.block_on(Engine::open(Open {
                endpoint: endpoint.to_string(),
                chain,
                asset,
                mode: Mode::from_legacy(legacy),
                development: local_development(),
                own: paths.into_iter().zip(addresses).collect(),
                feed,
                settings,
                list,
                prices: request.prices.map(|p| (p.coin, p.asset)),
                decimals: request.decimals,
            }))?;
            let mut i = self.lock_inner()?;
            i.session.key()?;
            i.send.end();
            i.send.engine = Some(engine);
            i.send.probe = Some(probe);
            Ok(json!({"source": source}).to_string())
        })())
    }

    /// Plans the send. `request_json` is `{"to", "amount"}` (atomic units) or
    /// `{"to", "all": true}`, with an optional `"prefer"` address path. `to` may be empty
    /// when sending everything: the question is then only how much can go. Returns
    /// `{"plan": …, "more": …}` or `{"problem": {"code": …}}`. Nothing is signed.
    pub fn send_plan(&self, request_json: String) -> Result<String, WalletError> {
        checked((|| {
            let mut request: Request = serde_json::from_str(&request_json)?;
            if request.to.is_empty() {
                anyhow::ensure!(request.all, "a recipient is needed");
                request.to = self
                    .lock_inner()?
                    .send
                    .probe
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("no send in progress"))?;
            }
            let mut engine = self.take_engine()?;
            let result = crate::runtime()?.block_on(engine.plan(&request));
            let planned = result.and_then(|planned| planned.to_json());
            {
                let mut i = self.lock_inner()?;
                i.send.run = None;
                i.send.confirmed = false;
            }
            self.return_engine(engine);
            planned
        })())
    }

    /// A page of the sources read and the totals. `filter_json` is a `send::view::Filter`.
    pub fn send_sources(&self, filter_json: String) -> Result<String, WalletError> {
        checked(self.with_engine(|engine| {
            let filter: Filter = if filter_json.trim().is_empty() {
                Filter::default()
            } else {
                serde_json::from_str(&filter_json)?
            };
            Ok(serde_json::to_string(&engine.view(&filter)?)?)
        }))
    }

    /// Includes (`Some(true)`), excludes (`Some(false)`) or returns to the default (`None`)
    /// one source. The plan must be made again.
    pub fn send_choose(&self, path: String, included: Option<bool>) -> Result<(), WalletError> {
        checked(self.with_engine(|engine| engine.choose(&path, included)))
    }

    /// Includes or excludes every source matching the filter. Returns how many.
    pub fn send_choose_matching(
        &self,
        filter_json: String,
        included: bool,
    ) -> Result<u32, WalletError> {
        checked(self.with_engine(|engine| {
            let filter: Filter = serde_json::from_str(&filter_json)?;
            Ok(u32::try_from(engine.choose_matching(&filter, included)?)?)
        }))
    }

    /// Changes one step of the plan (`{"gas_limit"?, "payer_path"?}`) and returns the plan.
    /// The plan must be confirmed again.
    pub fn send_edit_step(&self, index: u32, edit_json: String) -> Result<String, WalletError> {
        checked((|| {
            let edit: StepEdit = serde_json::from_str(&edit_json)?;
            let mut i = self.lock_inner()?;
            i.session.key()?;
            i.send.confirmed = false;
            i.send.run = None;
            let engine = i
                .send
                .engine
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("no send in progress"))?;
            engine.edit_step(usize::try_from(index)?, &edit)?;
            let plan = engine
                .plan_ref()
                .ok_or_else(|| anyhow::anyhow!("missing review"))?;
            Ok(json!({"plan": plan}).to_string())
        })())
    }

    /// The user's decision on the reviewed plan. `false` discards it. `true` lets
    /// `send_round` sign it.
    pub fn send_confirm(&self, allow: bool) -> Result<(), WalletError> {
        checked((|| {
            let mut i = self.lock_inner()?;
            i.session.key()?;
            if !allow {
                i.send.confirmed = false;
                i.send.run = None;
                if let Some(engine) = &mut i.send.engine {
                    engine.discard();
                }
                return Ok(());
            }
            // A resumed run is already in place: confirming it lets it go on.
            if i.send.run.is_none() {
                let run = i
                    .send
                    .engine
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("no send in progress"))?
                    .start()?;
                i.send.run = Some(run);
            }
            i.send.confirmed = true;
            Ok(())
        })())
    }

    /// Takes up a run that was interrupted: `state_json` is what the journal stored.
    /// Checks it strictly and returns `{"plan": …, "progress": …}` to show the user, who
    /// must confirm before `send_round` goes on. Nothing is sent by this call.
    pub fn send_resume(&self, endpoint: String, state_json: String) -> Result<String, WalletError> {
        checked((|| {
            let chain = serde_json::from_str::<serde_json::Value>(&state_json)?["plan"]["network"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("missing network"))?
                .to_string();
            let (endpoint, _) = self.request(&endpoint, &chain, &[])?;
            let batch = self.lock_inner()?.send.settings.run_batch;
            let run = Run::resume(&state_json, &endpoint, local_development(), batch)?;
            let answer = json!({"plan": run.plan(), "progress": run.progress()}).to_string();
            let mut i = self.lock_inner()?;
            i.session.key()?;
            i.send.end();
            i.send.run = Some(run);
            Ok(answer)
        })())
    }

    /// Signs and sends the next round of the confirmed plan and follows the receipts of
    /// what was sent. The journal receives the state before anything is broadcast. Returns
    /// the run's progress; call again until it is finished.
    pub fn send_round(&self, journal: Arc<dyn SendJournal>) -> Result<String, WalletError> {
        checked((|| {
            let secrets = self.secrets()?;
            let mut run = {
                let mut i = self.lock_inner()?;
                i.session.key()?;
                anyhow::ensure!(i.send.confirmed, "plan not confirmed");
                i.send
                    .run
                    .take()
                    .ok_or_else(|| anyhow::anyhow!("no run in progress"))?
            };
            let result = (|| {
                let keys = KeyChain::new(&secrets.words, &secrets.passphrase)?;
                crate::runtime()?.block_on(run.advance(&keys, &Bridge(journal)))
            })();
            drop(secrets);
            if let Ok(mut i) = self.inner.lock()
                && i.session.key().is_ok()
                && i.send.run.is_none()
            {
                i.send.run = Some(run);
            }
            Ok(serde_json::to_string(&result?)?)
        })())
    }

    /// Ends the send and forgets what was read. A run in progress can be resumed from
    /// its journal.
    pub fn send_cancel(&self) {
        if let Ok(mut i) = self.inner.lock() {
            i.send.end();
        }
    }
}
