//! Epic's account balance and promotional rewards are separate amounts.
//! Never derive a cash balance from rewards, entitlements or a game's currency.
use super::{epic::Epic, epic_id};
use crate::{accounts, Cx, Launcher, D};
use egs_api::EpicGames;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use tokio::{sync::Semaphore, task::AbortHandle};

const ENDPOINT: &str = "https://egs-platform-service.store.epicgames.com/api/v1/private/egs/account/wallet?store=EGS&locale=ru";
const LIMIT: usize = 32 * 1024;
const SIGN_IN: &str = "Нужен вход";
const UNAVAILABLE: &str = "Недоступно";
const NETWORK: &str = "Нет ответа";
const LATER: &str = "Повторите позже";
static READS: Semaphore = Semaphore::const_new(3);

#[derive(Debug, PartialEq, Eq)]
struct Amounts {
    balance: Option<String>,
    rewards: Option<String>,
}

type Reply = Result<Amounts, &'static str>;

// The service returns a localized string with its currency, not minor units.
fn amount(node: &Value, kind: &str) -> Option<String> {
    if node["__typename"] != kind {
        return None;
    }
    let value = node["balance"].as_str()?.trim_matches(' ');
    if value.chars().count() > 22
        || !value.bytes().any(|b| b.is_ascii_digit())
        || !value.chars().any(|c| c.is_alphabetic() || currency(c))
        || !value.chars().all(|c| {
            c.is_ascii_digit()
                || c.is_alphabetic()
                || currency(c)
                || matches!(c, ',' | '.' | ' ' | '\u{a0}' | '\u{202f}' | '\'')
        })
    {
        return None;
    }
    Some(value.to_owned())
}

fn currency(c: char) -> bool {
    matches!(c, '$' | '£' | '¥' | '\u{20a0}'..='\u{20cf}')
}

fn parse(data: &[u8], owner: &str) -> Reply {
    let v: Value = serde_json::from_slice(data).map_err(|_| UNAVAILABLE)?;
    if v["__typename"] != "Wallet"
        || !v["errorMessage"].is_null()
        || !v["errorCode"].is_null()
        || v.get("accountId").is_some_and(|id| id != owner)
    {
        return Err(UNAVAILABLE);
    }
    let balance = amount(&v["wallet"], "EpicWalletSupported");
    let rewards = amount(&v["epicRewards"], "EpicRewardsSupported");
    if balance.is_none() && rewards.is_none() {
        return Err(UNAVAILABLE);
    }
    Ok(Amounts { balance, rewards })
}

async fn read(session: Weak<EpicGames>, owner: String) -> Reply {
    let _permit = READS.acquire().await.map_err(|_| NETWORK)?;
    let api = session.upgrade().ok_or(SIGN_IN)?;
    let user = api.user_details();
    if !epic_id(&owner) || user.account_id.as_deref() != Some(owner.as_str()) {
        return Err(SIGN_IN);
    }
    let token = user
        .access_token()
        .filter(|s| !s.is_empty())
        .ok_or(SIGN_IN)?;
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| NETWORK)?;
    let mut response = client
        .get(ENDPOINT)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| NETWORK)?;
    match response.status() {
        StatusCode::OK => (),
        StatusCode::UNAUTHORIZED => return Err(SIGN_IN),
        StatusCode::FORBIDDEN => return Err("Нет доступа"),
        StatusCode::TOO_MANY_REQUESTS => return Err(LATER),
        _ => return Err(UNAVAILABLE),
    }
    let mut data = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(|_| NETWORK)? {
        if bytes.len() > LIMIT - data.len() {
            return Err(UNAVAILABLE);
        }
        data.extend_from_slice(&bytes);
    }
    parse(&data, &owner)
}

pub(in crate::accounts) struct Request {
    slot: u64,
    owner: String,
    session: Weak<EpicGames>,
    job: Option<AbortHandle>,
    at: Instant,
    reply: Option<Reply>,
}

impl Drop for Request {
    fn drop(&mut self) {
        if let Some(task) = self.job.take() {
            task.abort();
        }
    }
}

impl Request {
    fn current(&self, e: &Epic) -> bool {
        self.slot == e.generation
            && self.owner == e.id
            && e.session
                .as_ref()
                .is_some_and(|s| self.session.ptr_eq(&Arc::downgrade(s)))
    }

    fn cached(&self, manual: bool) -> bool {
        self.reply.is_none()
            || (self.at.elapsed() < Duration::from_secs(60)
                && (!manual || matches!(self.reply, Some(Err(LATER)))))
    }
}

pub(super) fn display(e: &Epic) -> (Option<String>, Option<String>) {
    let Some(request) = e.wallet.as_ref().filter(|request| request.current(e)) else {
        return (None, e.session.is_none().then(|| SIGN_IN.into()));
    };
    match &request.reply {
        Some(Ok(amounts)) => (
            amounts.balance.clone(),
            amounts
                .rewards
                .as_ref()
                .map(|value| format!("Награды · {value}")),
        ),
        Some(Err(reason)) => (None, Some((*reason).into())),
        None => (None, Some("Обновление…".into())),
    }
}

impl Launcher {
    pub(crate) fn refresh_epic_wallets(&mut self, cx: &mut Cx) {
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let manual = self.popup == D::Balances;
        let Some(service) = accounts::service() else {
            return;
        };
        for e in std::iter::once(&mut self.rt.egs).chain(&mut self.rt.accounts.epic) {
            let Some(api) = e.session.as_ref().filter(|_| epic_id(&e.id)) else {
                continue;
            };
            if e.wallet
                .as_ref()
                .is_some_and(|r| r.current(e) && r.cached(manual))
            {
                continue;
            }
            let slot = e.generation;
            let session = Arc::downgrade(api);
            let job = service.spawn(read(session.clone(), e.id.clone()));
            let ticket = job.id();
            e.wallet = Some(Request {
                slot,
                owner: e.id.clone(),
                session,
                job: Some(job.abort_handle()),
                at: Instant::now(),
                reply: None,
            });
            cx.spawn(async move |weak, cx| {
                let reply = job.await.unwrap_or(Err(NETWORK));
                let _ = weak.update(cx, |app, cx| {
                    let Some(e) = std::iter::once(&mut app.rt.egs)
                        .chain(&mut app.rt.accounts.epic)
                        .find(|e| e.generation == slot)
                    else {
                        return;
                    };
                    if !e.wallet.as_ref().is_some_and(|r| {
                        r.current(e) && r.job.as_ref().is_some_and(|j| j.id() == ticket)
                    }) {
                        return;
                    }
                    if let Some(request) = &mut e.wallet {
                        request.job = None;
                        request.reply = Some(reply);
                        request.at = Instant::now();
                        if app.popup == D::Balances {
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const OWNER: &str = "11111111111111111111111111111111";

    fn response() -> Value {
        json!({
            "__typename": "Wallet",
            "wallet": {"__typename":"EpicWalletSupported","balance":"0,00\u{a0}€"},
            "epicRewards": {"__typename":"EpicRewardsSupported","balance":"9,63 €","rawBalance":963},
            "coupons": {"count": 1}
        })
    }

    fn decode(value: Value) -> Reply {
        parse(value.to_string().as_bytes(), OWNER)
    }

    #[test]
    fn account_balance_and_rewards_are_not_interchangeable() {
        let mut wallet = response();
        let amounts = decode(wallet.clone()).unwrap();
        assert_eq!(amounts.balance.as_deref(), Some("0,00\u{a0}€"));
        assert_eq!(amounts.rewards.as_deref(), Some("9,63 €"));
        wallet["wallet"]["__typename"] = "EpicWalletUnsupported".into();
        assert_eq!(decode(wallet.clone()).unwrap().balance, None);
        wallet["epicRewards"]["balance"] = Value::Null;
        assert_eq!(decode(wallet), Err(UNAVAILABLE));
    }

    #[test]
    fn rejects_error_responses_wrong_owner_and_untrusted_amounts() {
        assert_eq!(
            decode(json!({"errorMessage":"Unauthorized"})),
            Err(UNAVAILABLE)
        );
        let mut wallet = response();
        wallet["accountId"] = "a".repeat(32).into();
        assert_eq!(decode(wallet.clone()), Err(UNAVAILABLE));
        wallet["accountId"] = OWNER.into();
        for value in [
            json!(123),
            json!(""),
            json!("€\n0"),
            json!("12"),
            json!("12 €\u{202e}"),
            json!("12<x>"),
            json!("¥7".repeat(12)),
        ] {
            wallet["wallet"]["balance"] = value;
            assert!(decode(wallet.clone()).unwrap().balance.is_none());
        }
    }

    #[test]
    fn balances_cannot_follow_an_account_switch_or_a_reconnected_session() {
        let api = Arc::new(EpicGames::new());
        let mut account = Epic::default();
        account.id = OWNER.to_owned();
        account.generation = 1;
        account.session = Some(api.clone());
        account.wallet = Some(Request {
            slot: account.generation,
            owner: account.id.clone(),
            session: Arc::downgrade(&api),
            at: Instant::now(),
            job: None,
            reply: Some(decode(response())),
        });
        assert!(display(&account).0.is_some());
        account.generation = 2;
        assert!(display(&account).0.is_none());
        account.generation = 1;
        account.id = "b".repeat(32);
        assert!(display(&account).0.is_none());
        account.id = OWNER.to_owned();
        account.session = Some(Arc::new(EpicGames::new()));
        assert_eq!(display(&account), (None, None));
        account.session = None;
        assert_eq!(display(&account), (None, Some(SIGN_IN.into())));
    }

    #[test]
    fn manual_refresh_cannot_duplicate_pending_or_rate_limited_requests() {
        let mut r = Request {
            slot: 1,
            owner: OWNER.to_owned(),
            session: Weak::new(),
            job: None,
            at: Instant::now(),
            reply: None,
        };
        assert!(r.cached(true));
        r.reply = Some(decode(response()));
        assert!(r.cached(false));
        assert!(!r.cached(true));
        r.reply = Some(Err(LATER));
        assert!(r.cached(true));
        r.at -= Duration::from_secs(61);
        assert!(!r.cached(true));
        assert!(!r.cached(false));
    }
}
