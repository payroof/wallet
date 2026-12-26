//! The payment side of Payroof projects through the FFI: connecting, `payments.json`,
//! reading the address list, balances and the full check, payers, export and import, and
//! the preview of a collection from deposit contracts (run like a send, see `send`).
use super::{Wallet, WalletError, checked, local_development};
use crate::derivation::HARDENED;
use crate::ids::{AssetId, ChainId};
use crate::payments::view::{Local, ProjectMode};
use crate::payments::{Project, check, export, payers, probe, sweep};
use crate::payroof::api::Refused;
use crate::payroof::connect::{self, Ledger, Outcome};
use crate::spending::Mode;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Where the host stores `projects.json` in the middle of a call.
#[uniffi::export(with_foreign)]
pub trait AccountStore: Send + Sync {
    /// Stores `public_json` durably; `false` when it could not be stored.
    fn record(&self, public_json: String) -> bool;
}

/// A network to read, with the assets watched on it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Network {
    chain: String,
    endpoint: String,
    #[serde(default)]
    assets: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectRequest {
    origin: String,
    name: String,
    slot: u32,
    mode: ProjectMode,
    #[serde(default)]
    invite: Option<String>,
    /// Every enabled network.
    chains: Vec<Network>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PayersRequest {
    chain: String,
    endpoint: String,
    asset: String,
    #[serde(default)]
    retry: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SweepRequest {
    origin: String,
    id: String,
    endpoint: String,
    chain: String,
    asset: String,
    #[serde(default)]
    include: Vec<u32>,
    #[serde(default)]
    exclude: Vec<u32>,
}

struct Accounts<'a> {
    wallet: &'a Wallet,
    store: Arc<dyn AccountStore>,
}

impl Ledger for Accounts<'_> {
    fn stored(&self, slot: u32) -> Option<Project> {
        self.wallet.lock_inner().ok()?.book.of_slot(slot).cloned()
    }
    fn used(&self, slot: u32) -> bool {
        // Unreadable state counts as used: the safe answer.
        self.wallet
            .lock_inner()
            .map_or(true, |i| i.projects.payment_used(slot))
    }
    fn set_used(&self, slot: u32, used: bool) -> anyhow::Result<()> {
        let public = {
            let mut i = self.wallet.lock_inner()?;
            i.projects.set_payment_used(slot, used);
            serde_json::to_string(&i.projects)?
        };
        anyhow::ensure!(self.store.record(public), "the account could not be stored");
        Ok(())
    }
}

/// What a host shows of a project.
fn summary(project: &Project, connected: bool) -> Value {
    json!({
        "slot": project.slot,
        "origin": project.origin,
        "id": project.id,
        "name": project.name,
        "mode": project.mode,
        "blocked": project.health(),
        "unverified": project.unverified,
        "merchant": project.merchant,
        "next_address_index": project.next_address_index,
        "known": project.known_count(),
        "quota": project.quota,
        "chains": project.chains,
        "terms": project.ranges.iter().map(|r| json!({
            "chain": r.chain, "from_index": r.from_index, "factory": r.factory,
            "fee_bps": r.fee_bps, "fee_recipient": r.fee_recipient,
            "acknowledged": r.acknowledged,
        })).collect::<Vec<_>>(),
        "fee_warnings": project.fee_warnings(),
        "check": check::progress(project, check::Kind::All),
        "connected": connected,
    })
}

/// The slots 0.4.1 settings show as used: of its API connections, and of cached balances
/// of payment addresses.
fn legacy_slots(settings: &Value) -> Vec<u32> {
    let connections = settings["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| u32::try_from(c["slot"].as_u64()?).ok());
    let balances = settings["balances"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, _)| {
            let (slot, rest) = key.strip_prefix("m/44'/60'/")?.split_once("'/")?;
            rest.starts_with("1/").then(|| slot.parse().ok())?
        });
    connections
        .chain(balances)
        .filter(|slot| *slot < HARDENED)
        .collect()
}

impl Wallet {
    /// A copy of a project, for work that must not hold the lock.
    fn project_copy(&self, origin: &str, id: &str) -> anyhow::Result<Project> {
        let i = self.lock_inner()?;
        i.session.key()?;
        Ok(i.book.get(origin, id)?.clone())
    }

    /// Changes a project as stored now.
    fn with_project<T>(
        &self,
        origin: &str,
        id: &str,
        change: impl FnOnce(&mut Project) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let mut i = self.lock_inner()?;
        i.session.key()?;
        change(i.book.get_mut(origin, id)?)
    }

    fn summary_of(&self, origin: &str, id: &str) -> anyhow::Result<Value> {
        let project = self.project_copy(origin, id)?;
        let connected = self.api(origin, id)?.is_some();
        Ok(summary(&project, connected))
    }

    fn local(&self, slot: u32) -> anyhow::Result<Local> {
        let secrets = self.secrets()?;
        Local::derive(&secrets.words, &secrets.passphrase, slot)
    }

    /// Reads the server's view of a project and takes it over if it verifies.
    fn refresh_view(&self, origin: &str, id: &str) -> anyhow::Result<()> {
        let project = self.project_copy(origin, id)?;
        let api = self.connected(origin, id)?;
        let local = self.local(project.slot)?;
        let view = crate::runtime()?.block_on(api.project(&project.name))?;
        self.with_project(origin, id, |project| {
            // A refusal is recorded on the project; it is not a failure of the call.
            let _ = project.adopt(&view, &local);
            Ok(())
        })
    }

    /// Asks the chain about the deposit addresses of a project that is not verified yet.
    /// No answer leaves it so, to be asked again by the next refresh.
    fn probe_terms(
        &self,
        origin: &str,
        id: &str,
        chains: &[probe::Chain],
    ) -> anyhow::Result<Project> {
        let project = self.project_copy(origin, id)?;
        if !project.unverified {
            return Ok(project);
        }
        let local = self.local(project.slot)?;
        let trace = crate::runtime()?
            .block_on(probe::probe(
                &local,
                chains,
                &project.fee_terms(),
                local_development(),
            ))
            .ok();
        self.with_project(origin, id, |project| {
            project.probed(trace);
            Ok(())
        })?;
        self.project_copy(origin, id)
    }

    fn networks(&self, networks: Vec<Network>) -> anyhow::Result<Vec<probe::Chain>> {
        networks
            .into_iter()
            .map(|n| {
                let (endpoint, _) = self.request(&n.endpoint, &n.chain, &[])?;
                Ok(probe::Chain {
                    chain: n.chain,
                    endpoint: endpoint.to_string(),
                    assets: n.assets,
                })
            })
            .collect()
    }

    /// Takes a finished connect into the wallet.
    fn connected_outcome(
        &self,
        slot: u32,
        outcome: Outcome,
        chains: &[probe::Chain],
    ) -> anyhow::Result<Value> {
        let (origin, token, view, recovered) = match outcome {
            Outcome::NewAccount(reason) => {
                return Ok(json!({"outcome": "new_account_needed", "reason": reason}));
            }
            Outcome::Refused(code) => return Ok(json!({"outcome": "refused", "code": code})),
            Outcome::ProbeFailed => return Ok(json!({"outcome": "probe_failed"})),
            Outcome::Connected {
                origin,
                token,
                view,
                recovered,
            } => (origin, token, view, recovered),
        };
        let local = self.local(slot)?;
        if crate::payments::view::valid_id(&view.id) {
            let pin = crate::payroof::api::Api::pin(&origin, local_development())?;
            self.update(|s| {
                s.credentials.insert(
                    format!("{origin}#{}", view.id),
                    super::Credential {
                        token: token.to_string(),
                        origin_pin: pin,
                    },
                );
                Ok(())
            })?;
        }
        let project = {
            let mut i = self.lock_inner()?;
            let mut project = i
                .book
                .of_slot(slot)
                .cloned()
                .unwrap_or_else(|| Project::new(slot, &origin, &local));
            project.origin.clone_from(&origin);
            let verified = project.adopt(&view, &local).is_ok();
            // The merchant is the account's first address: what is collected shows there.
            if verified && project.mode == Some(ProjectMode::Create2) {
                i.projects.add_address(slot, Some(0))?;
            }
            i.book.put(project.clone());
            project
        };
        let project = self.probe_terms(&project.origin, &project.id, chains)?;
        Ok(json!({
            "outcome": if project.health().is_some() { "blocked" } else { "connected" },
            "recovered": recovered,
            "project": summary(&project, true),
        }))
    }
}

#[uniffi::export]
impl Wallet {
    /// Loads what `payments_json` returned earlier (empty text: nothing yet).
    pub fn payments_load(&self, payments_json: String) -> Result<(), WalletError> {
        checked((|| {
            let book = crate::payments::Book::parse(&payments_json)?;
            self.lock_inner()?.book = book;
            Ok(())
        })())
    }

    /// The content of `payments.json`. Public data: store it after every call that
    /// changes a project.
    pub fn payments_json(&self) -> Result<String, WalletError> {
        checked((|| Ok(serde_json::to_string(&self.lock_inner()?.book)?))())
    }

    /// Marks the accounts that settings written by 0.4.1 show as registered. Call before
    /// those settings are replaced, then store `public_json`. `true` when anything
    /// changed.
    pub fn adopt_legacy_settings(&self, settings_json: String) -> Result<bool, WalletError> {
        checked((|| {
            let slots = legacy_slots(&serde_json::from_str(&settings_json)?);
            let mut i = self.lock_inner()?;
            let mut changed = false;
            for slot in slots {
                changed |= !i.projects.payment_used(slot);
                i.projects.set_payment_used(slot, true);
            }
            Ok(changed)
        })())
    }

    /// A slot no account ever had, to create and connect a fresh one.
    pub fn next_unused_account(&self) -> Result<u32, WalletError> {
        checked((|| {
            let i = self.lock_inner()?;
            Ok(i.projects
                .next_unused(|slot| i.book.of_slot(slot).is_some()))
        })())
    }

    /// Connects an account to a project: recovers the account's project on this server,
    /// or registers a new one when its payment addresses were never used.
    /// `request_json` is `{"origin", "name", "slot", "mode": "bip32"|"create2",
    /// "invite"?, "chains": [{"chain", "endpoint", "assets": [id]}]}`.
    pub fn connect_project(
        &self,
        request_json: String,
        store: Arc<dyn AccountStore>,
    ) -> Result<String, WalletError> {
        checked((|| {
            let request: ConnectRequest = serde_json::from_str(&request_json)?;
            anyhow::ensure!(
                self.lock_inner()?.projects.is_visible(request.slot),
                "unknown account"
            );
            let chains = self.networks(request.chains)?;
            let secrets = self.secrets()?;
            let outcome = crate::runtime()?.block_on(connect::connect(
                &secrets.words,
                &secrets.passphrase,
                request.slot,
                &connect::Request {
                    origin: &request.origin,
                    name: &request.name,
                    mode: request.mode,
                    invite: request.invite.as_deref(),
                    chains: &chains,
                    development: local_development(),
                },
                &Accounts {
                    wallet: self,
                    store,
                },
            ))?;
            drop(secrets);
            Ok(self
                .connected_outcome(request.slot, outcome, &chains)?
                .to_string())
        })())
    }

    /// Every project the wallet has data of, deleted accounts included (the host shows
    /// those of listed accounts).
    pub fn payment_projects(&self) -> Result<String, WalletError> {
        checked((|| {
            let projects = self.lock_inner()?.book.projects.clone();
            let list = projects
                .iter()
                .map(|p| Ok(summary(p, self.api(&p.origin, &p.id)?.is_some())))
                .collect::<anyhow::Result<Vec<_>>>()?;
            Ok(serde_json::to_string(&list)?)
        })())
    }

    /// Reads and verifies the server's view of the project, and looks again at the chain
    /// while it is not verified. `chains_json` is every enabled network
    /// (`[{"chain", "endpoint", "assets": [id]}]`). Returns its summary; `blocked` says
    /// why it cannot be used.
    pub fn project_refresh(
        &self,
        origin: String,
        id: String,
        chains_json: String,
    ) -> Result<String, WalletError> {
        checked((|| {
            let chains = self.networks(serde_json::from_str(&chains_json)?)?;
            self.refresh_view(&origin, &id)?;
            self.probe_terms(&origin, &id, &chains)?;
            Ok(self.summary_of(&origin, &id)?.to_string())
        })())
    }

    /// Verifies the view and reads one page of paid addresses. Returns
    /// `{"added", "more", "project"}`; call again while `more`.
    pub fn project_sync(&self, origin: String, id: String) -> Result<String, WalletError> {
        checked((|| {
            self.refresh_view(&origin, &id)?;
            let project = self.project_copy(&origin, &id)?;
            let (mut added, mut more) = (0u32, false);
            if project.blocked.is_none() {
                let api = self.connected(&origin, &id)?;
                let runtime = crate::runtime()?;
                let mut from = project.cursor.clone();
                let page = match runtime.block_on(api.addresses(&project.name, from.as_deref())) {
                    // The server no longer takes the cursor: read the list again from its
                    // start, once until the list has been read to its end.
                    Err(error)
                        if from.is_some()
                            && !project.restarted
                            && error
                                .downcast_ref::<Refused>()
                                .is_some_and(|r| r.code == "invalid_cursor") =>
                    {
                        self.with_project(&origin, &id, |held| {
                            if held.cursor == from {
                                held.cursor = None;
                                held.restarted = true;
                            }
                            Ok(())
                        })?;
                        from = None;
                        runtime.block_on(api.addresses(&project.name, None))?
                    }
                    page => page?,
                };
                let items: Vec<(&str, u32)> = page
                    .items
                    .iter()
                    .map(|item| (item.chain.as_str(), item.index))
                    .collect();
                (added, more) = self.with_project(&origin, &id, |held| {
                    held.take_page(from.as_deref(), &items, &page.next, page.has_more)
                })?;
            }
            Ok(json!({
                "added": added, "more": more, "project": self.summary_of(&origin, &id)?
            })
            .to_string())
        })())
    }

    /// The owner has seen the project's fee rates.
    pub fn acknowledge_fees(&self, origin: String, id: String) -> Result<(), WalletError> {
        checked(self.with_project(&origin, &id, |project| {
            project.acknowledge_fees();
            Ok(())
        }))
    }

    /// Cached totals per asset: `[{"chain", "asset", "total", "addresses", "checked_at",
    /// "missing", "stale"}]`.
    pub fn project_balances(&self, origin: String, id: String) -> Result<String, WalletError> {
        checked((|| {
            Ok(serde_json::to_string(&check::totals(
                &self.project_copy(&origin, &id)?,
            ))?)
        })())
    }

    /// Starts a pass over the known addresses or over every index (`check::Request`):
    /// `{"kind": "known"|"all", "limit"?, "chains": [{"chain", "assets": [id]}]}`.
    pub fn check_start(
        &self,
        origin: String,
        id: String,
        request_json: String,
    ) -> Result<String, WalletError> {
        checked((|| {
            let request: check::Request = serde_json::from_str(&request_json)?;
            let progress =
                self.with_project(&origin, &id, |project| check::start(project, &request))?;
            Ok(serde_json::to_string(&progress)?)
        })())
    }

    /// Reads one bounded portion of the pass of `kind` (`"known"` or `"all"`; the two are
    /// kept apart). `endpoints_json` maps each chain to its endpoint. Returns the progress,
    /// `null` when no such pass was started; stop calling to pause, call again to continue.
    pub fn check_step(
        &self,
        origin: String,
        id: String,
        kind: String,
        endpoints_json: String,
    ) -> Result<String, WalletError> {
        checked((|| {
            let kind: check::Kind = serde_json::from_value(Value::String(kind))?;
            let endpoints: BTreeMap<String, String> = serde_json::from_str(&endpoints_json)?;
            let portion =
                self.with_project(&origin, &id, |project| check::portion(project, kind))?;
            if let Some(portion) = portion {
                let outcome = (|| {
                    let endpoint = endpoints
                        .get(&portion.chain)
                        .ok_or_else(|| anyhow::anyhow!("no endpoint for this network"))?;
                    let (endpoint, _) = self.request(endpoint, &portion.chain, &[])?;
                    crate::runtime()?.block_on(check::read(
                        &portion,
                        &endpoint,
                        local_development(),
                    ))
                })()
                // Transport errors carry no URL, so no provider key is in the text.
                .map_err(|error| error.to_string());
                self.with_project(&origin, &id, |project| {
                    check::apply(project, &portion, outcome);
                    Ok(())
                })?;
            }
            let progress = check::progress(&self.project_copy(&origin, &id)?, kind);
            Ok(serde_json::to_string(&progress)?)
        })())
    }

    /// Looks for the payers of one asset, one bounded part per call:
    /// `{"chain", "endpoint", "asset", "retry"?}`. Returns `{"checked", "not_checked",
    /// "finished"}`.
    pub fn payers_step(
        &self,
        origin: String,
        id: String,
        request_json: String,
    ) -> Result<String, WalletError> {
        checked((|| {
            let request: PayersRequest = serde_json::from_str(&request_json)?;
            let chain: ChainId = request.chain.parse()?;
            anyhow::ensure!(
                request.asset.parse::<AssetId>()?.chain == chain,
                "asset chain mismatch"
            );
            let (endpoint, _) = self.request(&request.endpoint, &request.chain, &[])?;
            let mut project = self.project_copy(&origin, &id)?;
            let keys = self.keys()?;
            let progress = crate::runtime()?.block_on(payers::step(
                &mut project,
                &request.asset,
                &payers::Sources {
                    endpoint: &endpoint,
                    keys: &keys.0,
                    development: local_development(),
                },
                request.retry,
            ))?;
            self.with_project(&origin, &id, |held| {
                if let Some(found) = project.payers.remove(&request.asset) {
                    held.payers.insert(request.asset.clone(), found);
                }
                held.scan = project.scan.take();
                Ok(())
            })?;
            Ok(serde_json::to_string(&progress)?)
        })())
    }

    /// The export document of a project: public data, no token.
    pub fn export_project(&self, origin: String, id: String) -> Result<String, WalletError> {
        checked((|| {
            let project = self.project_copy(&origin, &id)?;
            Ok(serde_json::to_string(&export::export(&project)?)?)
        })())
    }

    /// Takes an export in: refused unless its key, namespace and recipient are this
    /// wallet's. Adds the account if it is not listed. Store `public_json` and
    /// `payments_json` afterwards. Returns the project's summary.
    pub fn import_project(&self, document_json: String) -> Result<String, WalletError> {
        checked((|| {
            let document = export::parse(&document_json)?;
            anyhow::ensure!(document.slot < HARDENED, "invalid account");
            let local = self.local(document.slot)?;
            let (origin, id) = {
                let mut i = self.lock_inner()?;
                i.session.key()?;
                let project = export::import(&i.book, &document, &local, local_development())?;
                let slot = project.slot;
                if !i.projects.is_visible(slot) {
                    i.projects.add(document.name.clone(), Some(slot))?;
                }
                i.projects.set_payment_used(slot, true);
                if project.mode == Some(ProjectMode::Create2) {
                    i.projects.add_address(slot, Some(0))?;
                }
                let named = (project.origin.clone(), project.id.clone());
                i.book.put(project);
                named
            };
            Ok(self.summary_of(&origin, &id)?.to_string())
        })())
    }

    /// What collecting one asset from the project's deposit contracts would do now:
    /// `{"origin", "id", "endpoint", "chain", "asset", "include"?, "exclude"?}`. Returns
    /// `{"preview": …}`, which `send_confirm` and `send_round` carry out, or
    /// `{"problem": {"code": …}, "excluded": [...]}`.
    pub fn sweep_preview(&self, request_json: String, legacy: bool) -> Result<String, WalletError> {
        checked((|| {
            let request: SweepRequest = serde_json::from_str(&request_json)?;
            let project = self.project_copy(&request.origin, &request.id)?;
            let (endpoint, _) = self.request(&request.endpoint, &request.chain, &[])?;
            let (settings, list) = {
                let mut i = self.lock_inner()?;
                i.send.end();
                (i.send.settings.clone(), i.send.list.clone())
            };
            let outcome = crate::runtime()?.block_on(sweep::preview(
                &project,
                sweep::Context {
                    endpoint: &endpoint,
                    development: local_development(),
                    mode: Mode::from_legacy(legacy),
                    list,
                    fee_cap: settings.fee_cap()?,
                    fee_budget: settings.fee_budget()?,
                },
                &sweep::Request {
                    chain: request.chain,
                    asset: request.asset,
                    include: request.include,
                    exclude: request.exclude,
                },
            ))?;
            Ok(match outcome {
                sweep::Outcome::Problem(problem, excluded) => {
                    json!({"problem": problem, "excluded": excluded})
                }
                sweep::Outcome::Preview(preview, priority) => {
                    let mut i = self.lock_inner()?;
                    i.session.key()?;
                    i.send
                        .draft_sweep(preview.plan.clone(), priority, &endpoint);
                    json!({ "preview": preview })
                }
            }
            .to_string())
        })())
    }
}

#[cfg(test)]
mod tests;
