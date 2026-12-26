//! Connecting an account to its project. The one rule above all: the payment addresses
//! of an account are never registered twice, because a server that does not know they
//! were handed out before would hand them out again.
//!
//! 1. Recovery is tried first: the account's project may exist on this server.
//! 2. An account whose addresses count as used is never registered.
//! 3. Otherwise the chain is asked whether the addresses were ever used (a wallet restored
//!    from words); only an account with no trace at all is registered, and it is marked
//!    used, durably, before the request is sent.
use crate::create2::Terms;
use crate::payments::Project;
use crate::payments::probe::{self, Chain, Trace};
use crate::payments::view::{self, Local, ProjectMode, ProjectView};
use crate::payroof::api::{self, Api, Refused};
use serde_json::json;
use zeroize::Zeroizing;

/// What the connect needs of the wallet's stored state.
pub trait Ledger: Sync {
    /// The project the account had, if any.
    fn stored(&self, slot: u32) -> Option<Project>;
    fn used(&self, slot: u32) -> bool;
    /// Marks the account's addresses, and stores the mark before returning.
    fn set_used(&self, slot: u32, used: bool) -> anyhow::Result<()>;
}

pub struct Request<'a> {
    pub origin: &'a str,
    pub name: &'a str,
    pub mode: ProjectMode,
    pub invite: Option<&'a str>,
    /// Every enabled network, to look for traces on.
    pub chains: &'a [Chain],
    pub development: bool,
}

/// Why the account can't get a new project; a fresh account can.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NewAccount {
    /// Its addresses were registered before, or it has another project.
    Used,
    /// The chain shows that its addresses were used.
    History,
}

pub enum Outcome {
    Connected {
        origin: String,
        token: Zeroizing<String>,
        view: Box<ProjectView>,
        recovered: bool,
    },
    NewAccount(NewAccount),
    /// The server does not register: `invite_required`, `invalid_invite`, `invite_used`
    /// or `registration_closed`.
    Refused(String),
    /// The chain could not be asked, so nothing was registered. Try again.
    ProbeFailed,
}

const REGISTRATION_REFUSALS: [&str; 4] = [
    "invite_required",
    "invalid_invite",
    "invite_used",
    "registration_closed",
];
/// The server already holds these keys: nothing to register, only to recover.
const TAKEN: [&str; 3] = ["project_exists", "watch_root_in_use", "namespace_in_use"];

async fn recovered(
    mnemonic: &str,
    passphrase: &str,
    local: &Local,
    request: &Request<'_>,
    origin: &str,
    ledger: &dyn Ledger,
) -> anyhow::Result<Option<Outcome>> {
    let Some(access) = api::recover(
        origin,
        mnemonic,
        passphrase,
        local.slot,
        request.development,
    )
    .await?
    else {
        return Ok(None);
    };
    let view = view_of(origin, &access.project, &access.token, request.development).await?;
    ledger.set_used(local.slot, true)?;
    let other = ledger
        .stored(local.slot)
        .is_some_and(|p| !p.id.is_empty() && p.id != view.id);
    Ok(Some(if other {
        Outcome::NewAccount(NewAccount::Used)
    } else {
        Outcome::Connected {
            origin: origin.to_string(),
            token: access.token,
            view: Box::new(view),
            recovered: true,
        }
    }))
}

async fn view_of(
    origin: &str,
    name: &str,
    token: &str,
    development: bool,
) -> anyhow::Result<ProjectView> {
    let pin = Api::pin(origin, development)?;
    Api::new(origin, token.to_string(), pin, development)?
        .project(name)
        .await
}

pub async fn connect(
    mnemonic: &str,
    passphrase: &str,
    slot: u32,
    request: &Request<'_>,
    ledger: &dyn Ledger,
) -> anyhow::Result<Outcome> {
    let origin = api::origin(request.origin, request.development)?;
    anyhow::ensure!(view::valid_name(request.name), "invalid project name");
    let local = Local::derive(mnemonic, passphrase, slot)?;
    if let Some(outcome) = recovered(mnemonic, passphrase, &local, request, &origin, ledger).await?
    {
        return Ok(outcome);
    }
    if ledger.used(slot) || ledger.stored(slot).is_some() {
        return Ok(Outcome::NewAccount(NewAccount::Used));
    }
    let free = [Terms::free(&local.merchant)];
    match probe::probe(&local, request.chains, &free, request.development).await {
        Err(_) => return Ok(Outcome::ProbeFailed),
        Ok(Trace::Found) => {
            ledger.set_used(slot, true)?;
            return Ok(Outcome::NewAccount(NewAccount::History));
        }
        Ok(Trace::None) => {}
    }
    let http = crate::http::client()?;
    let altcha = api::proof(&http, &origin, "project").await?;
    let recovery_key = crate::payroof::recovery::public(mnemonic, passphrase, slot)?;
    let mut body = json!({
        "project": request.name,
        "recovery_key": {"algorithm": "ed25519", "public_key": recovery_key},
        "mode": request.mode,
        "altcha": altcha
    });
    match request.mode {
        ProjectMode::Bip32 => body["watch_root"] = serde_json::to_value(&local.watch_root)?,
        ProjectMode::Create2 => {
            body["create2"] =
                json!({"namespace": local.namespace_hex(), "merchant": local.merchant});
        }
    }
    if let Some(invite) = request.invite {
        body["invite"] = json!(invite);
    }
    ledger.set_used(slot, true)?;
    let registered = match api::register(&http, &origin, &body).await {
        Ok(registered) => registered,
        Err(error) => {
            let Some(refused) = error.downcast_ref::<Refused>() else {
                return Err(error);
            };
            if TAKEN.contains(&refused.code.as_str()) {
                return Ok(
                    recovered(mnemonic, passphrase, &local, request, &origin, ledger)
                        .await?
                        .unwrap_or(Outcome::NewAccount(NewAccount::Used)),
                );
            }
            // A definite refusal: nothing was registered, so the account stays unused.
            if (400..500).contains(&refused.status) && refused.status != 408 {
                ledger.set_used(slot, false)?;
                if REGISTRATION_REFUSALS.contains(&refused.code.as_str()) {
                    return Ok(Outcome::Refused(refused.code.clone()));
                }
            }
            return Err(error);
        }
    };
    let view = view_of(
        &origin,
        &registered.project,
        &registered.token,
        request.development,
    )
    .await?;
    Ok(Outcome::Connected {
        origin,
        token: registered.token,
        view: Box::new(view),
        recovered: false,
    })
}

#[cfg(test)]
mod tests;
