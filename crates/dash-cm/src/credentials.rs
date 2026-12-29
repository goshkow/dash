//! A password is used once, on the CM socket chosen by the handshake.
use super::{
    AuthEvent, Connection, DEFAULT_DEVICE_NAME, DEFAULT_WEBSITE_ID, Error, LoggedOn, Result,
    build_device_details, log_on_with_token, steamid_from_refresh_token,
};
use std::sync::{Arc, Mutex};
use steam_cm_protocol::{GuardKind, auth::credentials as auth};
use tokio::{
    sync::{mpsc::UnboundedSender, oneshot},
    time::{Duration, sleep},
};
use zeroize::Zeroizing;

pub(super) struct Input {
    account: String,
    password: Zeroizing<String>,
}

impl Input {
    pub(super) fn new(account: String, password: String) -> Result<Self> {
        let password = Zeroizing::new(password);
        if account.trim().is_empty() || password.is_empty() {
            return Err(Error::Authentication("missing Steam credentials".into()));
        }
        Ok(Self { account, password })
    }
}

type Code = Zeroizing<String>;

/// A separate slot per attempt. It holds a sender only while a code is
/// requested, so a premature or duplicate submission cannot be queued.
#[derive(Debug, Default)]
pub(super) struct Guard(Mutex<Option<oneshot::Sender<Code>>>);

impl Guard {
    pub(super) fn submit(&self, code: String) -> Result<()> {
        let code = Zeroizing::new(code);
        let trimmed = code.trim();
        if trimmed.len() != 5 || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error::Authentication("invalid Steam Guard code".into()));
        }
        let sender = self.0.lock().map_err(|_| Error::Closed)?.take();
        sender
            .ok_or_else(|| Error::Authentication("no Steam Guard code requested".into()))?
            .send(Zeroizing::new(trimmed.to_ascii_uppercase()))
            .map_err(|_| Error::Closed)
    }

    fn prompt(
        &self,
        session: &auth::CredentialSession,
        events: &UnboundedSender<AuthEvent>,
    ) -> Result<Confirmation> {
        let mut pending = None;
        if let Some(kind) = session.preferred_guard_kind() {
            if matches!(kind, GuardKind::EmailCode | GuardKind::DeviceCode) {
                let (send, receive) = oneshot::channel();
                *self.0.lock().map_err(|_| Error::Closed)? = Some(send);
                pending = Some((kind.clone(), receive));
            }
            events
                .send(AuthEvent::GuardRequired(kind))
                .map_err(|_| Error::Closed)?;
        }
        Ok(Confirmation {
            pending,
            mobile: session
                .allowed_confirmations
                .contains(&GuardKind::DeviceConfirmation),
        })
    }
}

struct Confirmation {
    pending: Option<(GuardKind, oneshot::Receiver<Code>)>,
    mobile: bool,
}

impl Confirmation {
    /// Steam can offer an authenticator code and mobile approval together.
    /// Keep polling in that case, without losing the outstanding code prompt.
    async fn next_code(&mut self, interval: Duration) -> Result<Option<(GuardKind, Code)>> {
        let Some((kind, mut receiver)) = self.pending.take() else {
            sleep(interval).await;
            return Ok(None);
        };
        tokio::select! {
            biased;
            code = &mut receiver => Ok(Some((kind, code.map_err(|_| Error::Closed)?))),
            _ = sleep(interval), if self.mobile => {
                self.pending = Some((kind, receiver));
                Ok(None)
            }
        }
    }
}

fn check_owner(steamid: u64, completed: &auth::CompletedAuth) -> Result<()> {
    if completed.account_name.trim().is_empty()
        || steamid_from_refresh_token(&completed.refresh_token) != Some(steamid)
    {
        return Err(Error::Authentication(
            "credential session owner mismatch".into(),
        ));
    }
    Ok(())
}

pub(super) async fn login(
    connection: Arc<tokio::sync::Mutex<Connection>>,
    events: &UnboundedSender<AuthEvent>,
    guard: Arc<Guard>,
    input: Input,
) -> Result<LoggedOn> {
    let mut connection = connection.lock().await;
    let session = auth::begin(
        &connection,
        input.account.trim(),
        &input.password,
        DEFAULT_DEVICE_NAME,
        build_device_details(),
        DEFAULT_WEBSITE_ID,
    )
    .await?;
    drop(input);

    let mut confirmation = guard.prompt(&session, events)?;
    loop {
        if let Some((kind, code)) = confirmation.next_code(session.interval).await? {
            auth::submit_guard_code(&connection, &session, &code, kind).await?;
            continue;
        }
        if let Some(completed) = auth::poll(&connection, &session).await? {
            drop(confirmation);
            check_owner(session.steamid, &completed)?;
            return log_on_with_token(
                &mut connection,
                &completed.refresh_token,
                Some(completed.account_name),
            )
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SteamClient, drive_auth};
    use tokio::{sync::mpsc, time::timeout};

    fn session(allowed_confirmations: Vec<GuardKind>) -> auth::CredentialSession {
        auth::CredentialSession {
            client_id: 1,
            request_id: vec![1],
            steamid: 42,
            interval: Duration::ZERO,
            allowed_confirmations,
        }
    }

    #[test]
    fn credentials_reject_empty_fields_and_preserve_password_whitespace() {
        assert!(Input::new(" ".into(), "x".into()).is_err());
        assert!(Input::new("test".into(), String::new()).is_err());
        let input = Input::new("test".into(), " x ".into()).unwrap();
        assert_eq!(input.password.as_str(), " x ");
    }

    #[test]
    fn require_a_refresh_token_for_the_credential_session_owner() {
        let mut completed = auth::CompletedAuth {
            account_name: "test".into(),
            // Synthetic payload {"sub":42}, never sent to Steam.
            refresh_token: "test.eyJzdWIiOjQyfQ.test".into(),
        };
        assert!(check_owner(42, &completed).is_ok());
        assert!(check_owner(43, &completed).is_err());
        completed.refresh_token.clear();
        assert!(check_owner(42, &completed).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn email_and_device_codes_are_one_shot_and_bound_to_a_prompt() {
        for kind in [GuardKind::EmailCode, GuardKind::DeviceCode] {
            let client = SteamClient::new();
            let (events, mut rx) = mpsc::unbounded_channel();
            assert!(client.submit_guard_code("ABCDE".into()).is_err());
            let mut prompt = client
                .guard
                .prompt(&session(vec![kind.clone()]), &events)
                .unwrap();
            assert!(matches!(rx.try_recv(), Ok(AuthEvent::GuardRequired(k)) if k == kind));
            assert!(client.submit_guard_code("A!CDE".into()).is_err());
            client.submit_guard_code(" a2cde ".into()).unwrap();
            assert!(client.submit_guard_code("ABCDE".into()).is_err());
            let (actual, code) = prompt.next_code(Duration::ZERO).await.unwrap().unwrap();
            assert_eq!(actual, kind);
            assert_eq!(code.as_str(), "A2CDE");
            assert!(prompt.next_code(Duration::ZERO).await.unwrap().is_none());
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn mobile_approval_polls_with_or_without_a_code_alternative() {
        use GuardKind::{DeviceCode, DeviceConfirmation};
        for kinds in [
            vec![],
            vec![DeviceConfirmation],
            vec![DeviceConfirmation, DeviceCode],
        ] {
            let client = SteamClient::new();
            let (events, mut rx) = mpsc::unbounded_channel();
            let session = session(kinds);
            let mut prompt = client.guard.prompt(&session, &events).unwrap();
            let can_type = match rx.try_recv() {
                Ok(AuthEvent::GuardRequired(DeviceCode)) => true,
                Ok(AuthEvent::GuardRequired(DeviceConfirmation)) => false,
                Err(_) if session.allowed_confirmations.is_empty() => false,
                _ => panic!("unexpected confirmation prompt"),
            };
            assert_eq!(
                can_type,
                session.allowed_confirmations.contains(&DeviceCode)
            );
            let next = timeout(Duration::from_secs(1), prompt.next_code(Duration::ZERO));
            assert!(next.await.unwrap().unwrap().is_none());
            assert_eq!(client.submit_guard_code("ABCDE".into()).is_ok(), can_type);
            if can_type {
                assert!(matches!(
                    prompt.next_code(Duration::ZERO).await,
                    Ok(Some((DeviceCode, _)))
                ));
            }
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dropping_events_cancels_the_wait_for_a_guard_code() {
        let client = SteamClient::new();
        let (events, mut rx) = mpsc::unbounded_channel();
        let guard = client.guard.clone();
        let task = tokio::spawn(async move {
            drive_auth(&events, async {
                let mut prompt = guard.prompt(&session(vec![GuardKind::EmailCode]), &events)?;
                prompt.next_code(Duration::from_secs(60)).await?;
                panic!("cancelled login continued");
            })
            .await;
        });
        assert!(matches!(
            rx.recv().await,
            Some(AuthEvent::GuardRequired(GuardKind::EmailCode))
        ));
        drop(rx);
        timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
        assert!(client.submit_guard_code("ABCDE".into()).is_err());
    }
}
