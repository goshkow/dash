//! A user-initiated Steam call. GPUI holds the only receiver: dismissing the
//! conversation cancels even an in-flight CM operation and drops the media host.
mod host;
use dash_cm::{
    voice::{Connected, Event, Incoming, Link},
    Social,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio::sync::watch;

type Result<T> = std::result::Result<T, &'static str>;
const MEDIA: &str = "Не удалось подключить звук. Проверьте WebView2";
const SESSION: &str = "Сеанс голосового чата прерван";
const TIMEOUT: &str = "Время ожидания соединения истекло";
const SIGNAL: &str = "Не удалось согласовать параметры звонка";
static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Starting,
    Calling,
    Live { since: Instant, muted: bool },
    Failed(&'static str),
    Ended,
}

// Keep the user's microphone choice separate from the temporary silence
// imposed by deafen. Only the effective pair goes to the local media host.
#[derive(Clone, Copy, Default)]
struct Controls {
    mic_muted: bool,
    deafened: bool,
}

impl Controls {
    fn mute(&mut self, muted: bool) -> bool {
        !self.deafened && std::mem::replace(&mut self.mic_muted, muted) != muted
    }

    fn deafen(&mut self, deafened: bool) -> bool {
        std::mem::replace(&mut self.deafened, deafened) != deafened
    }

    fn effective(self) -> (bool, bool) {
        (self.mic_muted || self.deafened, self.deafened)
    }

    fn message(self) -> Value {
        let (muted, deafened) = self.effective();
        json!({"type":"live","muted":muted,"deafened":deafened})
    }
}

#[derive(Clone, Copy)]
struct Status {
    state: State,
    deafened: bool,
    speaking: bool,
}

impl Status {
    fn new(state: State) -> Self {
        Self {
            state,
            deafened: false,
            speaking: false,
        }
    }

    fn set_speaking(&mut self, active: bool) -> bool {
        let active = active && !self.deafened && matches!(self.state, State::Live { .. });
        std::mem::replace(&mut self.speaking, active) != active
    }
}

pub(crate) struct Call {
    owner: u64,
    peer: u64,
    social: Social,
    status: watch::Receiver<Status>,
    control: watch::Sender<Controls>,
}
impl Call {
    fn current_status(&self) -> Status {
        let status = *self.status.borrow();
        if self.status.has_changed().is_err()
            && !matches!(status.state, State::Ended | State::Failed(_))
        {
            Status::new(State::Failed(SESSION))
        } else {
            status
        }
    }
    pub(crate) fn snapshot(&self) -> (State, bool) {
        let status = self.current_status();
        (status.state, status.deafened)
    }
    pub(crate) fn state(&self) -> State {
        self.current_status().state
    }
    pub(crate) fn deafened(&self) -> bool {
        self.current_status().deafened
    }
    pub(crate) fn speaking(&self) -> bool {
        self.current_status().speaking
    }
    pub(crate) fn current(&self, social: &Social, owner: u64, peer: u64) -> bool {
        self.owner == owner && self.peer == peer && self.social.same_session(social)
    }
    pub(crate) fn mute(&self, muted: bool) {
        if matches!(self.snapshot(), (State::Live { .. }, false)) {
            self.control.send_if_modified(|c| c.mute(muted));
        }
    }
    pub(crate) fn deafen(&self, deafened: bool) {
        if matches!(self.state(), State::Live { .. }) {
            self.control.send_if_modified(|c| c.deafen(deafened));
        }
    }
}

pub(crate) fn start(social: Social, owner: u64, peer: u64) -> Result<Call> {
    launch(social, owner, peer, None)
}

pub(crate) fn answer(social: Social, owner: u64, request: &Incoming) -> Result<Call> {
    launch(social, owner, request.peer(), Some(request))
}

fn launch(social: Social, owner: u64, peer: u64, request: Option<&Incoming>) -> Result<Call> {
    if cfg!(any(test, feature = "previews"))
        || owner == peer
        || !dash_cm::is_person(owner)
        || !dash_cm::is_person(peer)
    {
        return Err("Для звонка нужен друг в Steam");
    }
    let guard = SLOT
        .try_acquire()
        .map_err(|_| "Завершите предыдущий звонок")?;
    let runtime = crate::accounts::service().ok_or(SESSION)?;
    let incoming = request.map(Incoming::chat);
    let link = match request {
        Some(offer) => social
            .answer_voice(owner, offer)
            .ok_or("Звонок уже завершён или принят на другом устройстве")?,
        None => social.voice(owner, peer).ok_or_else(|| {
            if social
                .incoming_voice(owner)
                .is_some_and(|v| v.peer() == peer)
            {
                "Друг уже звонит. Дождитесь окончания вызова."
            } else {
                "Проверьте подключение и список друзей Steam"
            }
        })?,
    };
    let (tx, status) = watch::channel(Status::new(State::Starting));
    let (control, rx) = watch::channel(Controls::default());
    runtime.spawn(async move {
        let _guard = guard;
        if tx.is_closed() {
            return;
        }
        let mut link = link;
        let mut chat = None;
        // Never delay audio teardown for a network roundtrip. The CM worker
        // also handles a late response to an already cancelled request.
        let result = tokio::select! {
            biased;
            _=tx.closed()=>Ok(()),
            r=run(peer,incoming,&mut link,&mut chat,&tx,rx)=>r,
        };
        let state = result.map_or_else(State::Failed, |()| State::Ended);
        let _ = tx.send(Status::new(state));
        if let Some(id) = chat {
            let _ = tokio::time::timeout(Duration::from_secs(3), link.end(id)).await;
        }
    });
    Ok(Call {
        owner,
        peer,
        social,
        status,
        control,
    })
}

#[derive(serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Media {
    Ready,
    Offer {
        sdp: String,
        #[serde(default)]
        browser_version: String,
    },
    Applied,
    Connected,
    Ack {
        version: u32,
    },
    Live {
        muted: bool,
        deafened: bool,
    },
    Speaking {
        active: bool,
    },
    Stopped,
    Error {
        reason: String,
    },
}
fn parse(raw: &str) -> Result<Media> {
    if raw.len() > 160 * 1024 {
        return Err(MEDIA);
    }
    match serde_json::from_str(raw).map_err(|_| MEDIA)? {
        Media::Error { reason } => Err(match reason.as_str() {
            "mic_denied" => "Проверьте доступ к микрофону в Windows",
            "mic_missing" => "Подключите микрофон и повторите звонок",
            "mic_busy" => "Микрофон занят или недоступен",
            "mic" => "Микрофон недоступен. Проверьте устройство",
            "connection" => "Нет соединения с голосовым сервером Steam",
            "protocol" => SIGNAL,
            _ => MEDIA,
        }),
        Media::Stopped => Err(SESSION),
        msg => Ok(msg),
    }
}
fn send(engine: &host::Host, value: Value) -> Result<()> {
    engine.send(value.to_string()).then_some(()).ok_or(MEDIA)
}
async fn receive(engine: &mut host::Host) -> Result<Media> {
    parse(&engine.recv().await.ok_or(MEDIA)?)
}

// A call may start ringing only when the relay and local WebRTC engine
// independently attest to the same active negotiation.
#[derive(Default)]
struct Setup {
    applied: bool,
    ice: bool,
    relay: Option<Connected>,
}
impl Setup {
    fn ready(&self) -> bool {
        self.ice && self.applied && self.relay.is_some()
    }
}
#[derive(Default)]
struct Updates {
    queued: std::collections::VecDeque<(u64, String, Vec<u32>)>,
    last: Option<u64>,
    pending: Option<(u32, u64)>,
    seq: u32,
}
impl Updates {
    fn push(&mut self, version: u64, sdp: String, ssrcs: Vec<u32>) -> Result<()> {
        if self.last.is_some_and(|last| last >= version) {
            return Ok(());
        }
        if self.queued.len() >= 8 || sdp.is_empty() || sdp.len() > 128 * 1024 || ssrcs.len() > 32 {
            return Err(SIGNAL);
        }
        self.last = Some(version);
        self.queued.push_back((version, sdp, ssrcs));
        Ok(())
    }
    fn next(&mut self) -> Option<Value> {
        if self.pending.is_some() {
            return None;
        }
        let (version, sdp, ids) = self.queued.pop_front()?;
        self.seq = self.seq.wrapping_add(1);
        self.pending = Some((self.seq, version));
        Some(json!({"type":"description","version":self.seq,"sdp":sdp,"peer_ssrcs":ids}))
    }
    fn applied(&mut self, token: u32) -> Result<u64> {
        let (expected, version) = self.pending.ok_or(SIGNAL)?;
        if expected != token {
            return Err(SIGNAL);
        }
        self.pending = None;
        Ok(version)
    }
}

// CM delivers replies in order. Never hold the media loop while waiting for
// a receipt: pressing mute has to reach WebRTC even on a stalled connection.
type Receipt = tokio::sync::oneshot::Receiver<Result<()>>;
#[derive(Default)]
struct Receipts(std::collections::VecDeque<(tokio::time::Instant, Receipt)>);

impl Receipts {
    fn push(&mut self, receipt: Receipt) -> Result<()> {
        if self.0.len() >= 16 {
            return Err(SIGNAL);
        }
        self.0.push_back((
            tokio::time::Instant::now() + Duration::from_secs(2),
            receipt,
        ));
        Ok(())
    }

    async fn next(&mut self) -> Result<()> {
        // Leave the receiver and its original deadline in the queue when a
        // local action wins select! and cancels this temporary future.
        let Some((deadline, rx)) = self.0.front_mut() else {
            return std::future::pending().await;
        };
        let outcome = tokio::time::timeout_at(*deadline, rx)
            .await
            .map_err(|_| TIMEOUT)?
            .map_err(|_| SESSION)?;
        self.0.pop_front();
        outcome
    }
}

async fn run(
    peer: u64,
    incoming: Option<u64>,
    link: &mut Link,
    chat: &mut Option<u64>,
    tx: &watch::Sender<Status>,
    mut ctl: watch::Receiver<Controls>,
) -> Result<()> {
    use tokio::time::{sleep_until, timeout, Instant as Tick};
    // Steam acknowledges an incoming call before local media is created.
    // Outgoing calls must instead wait for both sides of the relay handshake.
    if let Some(expected) = incoming {
        let id = timeout(Duration::from_secs(10), link.answer())
            .await
            .map_err(|_| TIMEOUT)??;
        if id != expected || tx.is_closed() {
            return Err(SESSION);
        }
        *chat = Some(id);
    }
    let mut engine = host::start(true)?;
    let mut setup = Setup::default();
    let mut updates = Updates::default();
    timeout(Duration::from_secs(30), async {
        let prepare = async {
            if !matches!(receive(&mut engine).await?, Media::Ready) {
                return Err(MEDIA);
            }
            send(
                &engine,
                json!({"type":"start","microphone":true,"peer":(peer as u32).to_string()}),
            )?;
            let Media::Offer {
                sdp,
                browser_version,
            } = receive(&mut engine).await?
            else {
                return Err(SIGNAL);
            };
            Ok((sdp, browser_version))
        };
        let (sdp, browser_version) = tokio::select! {
            biased;
            _=link.recv(), if incoming.is_some()=>return Err(SESSION),
            offer=prepare=>offer?,
        };
        let answer = link.initiate(sdp, browser_version).await?;
        send(&engine, json!({"type":"answer","sdp":answer}))
    })
    .await
    .map_err(|_| TIMEOUT)??;
    let mut receipts = Receipts::default();
    let mut accepted = incoming.is_some();
    let mut bound = false;
    let mut live = None;
    let mut pending_audio = None;
    let mut deadline = Some(Tick::now() + Duration::from_secs(24));
    let mut update_limit = None;
    loop {
        let limit = deadline.into_iter().chain(update_limit).min();
        tokio::select! {
            biased;
            _=sleep_until(limit.unwrap_or_else(||Tick::now()+Duration::from_secs(1))), if limit.is_some()=>{
                return Err(if bound {MEDIA}else if chat.is_some()&&!accepted {"Друг не ответил"}else{TIMEOUT});
            }
            changed=ctl.changed(), if live.is_some() && pending_audio.is_none()=>{
                changed.map_err(|_|SESSION)?;
                let controls=*ctl.borrow_and_update();
                send(&engine,controls.message())?;
                pending_audio=Some(controls.effective());
                deadline=Some(Tick::now()+Duration::from_secs(2));
            }
            receipt=receipts.next()=>receipt?,
            msg=receive(&mut engine)=>match msg?{
                Media::Connected=>setup.ice=true,
                Media::Applied if !setup.applied=>setup.applied=true,
                Media::Ack{version}=>{
                    let v=updates.applied(version)?;
                    receipts.push(link.queue_ack(v)?)?;
                    update_limit=None;
                }
                Media::Live{muted,deafened} if bound && pending_audio==Some((muted,deafened))=>{
                    pending_audio=None;
                    deadline=None;
                    let since=*live.get_or_insert_with(Instant::now);
                    let previous=*tx.borrow();
                    let changed=!matches!(previous.state, State::Live{muted:old,..} if old==muted);
                    tx.send(Status{
                        state:State::Live{since,muted},
                        deafened,
                        speaking:previous.speaking && !deafened,
                    }).map_err(|_|SESSION)?;
                    if changed {
                        receipts.push(link.queue_status(chat.ok_or(SIGNAL)?,muted)?)?;
                    }
                }
                Media::Speaking{active}=>{
                    tx.send_if_modified(|status| status.set_speaking(active));
                }
                _=>return Err(SIGNAL),
            },
            event=link.recv()=>match event.ok_or(SESSION)?{
                Event::Connected(info) if !bound && setup.relay.is_none()=>setup.relay=Some(info),
                Event::Description{version,sdp,peer_ssrcs}=>updates.push(version,sdp,peer_ssrcs)?,
                Event::Declined(id) if *chat==Some(id)=>return Err("Друг отклонил звонок"),
                Event::Ended(id) if *chat==Some(id)=>{*chat=None;return Ok(())},
                Event::Accepted(id) if incoming.is_none() && *chat==Some(id) && !bound=>accepted=true,
                Event::Disconnected=>return Err(SESSION),
                _=>{}
            },
        }
        if setup.applied {
            if let Some(message) = updates.next() {
                send(&engine, message)?;
                update_limit = Some(Tick::now() + Duration::from_secs(12));
            }
        }
        if !bound && accepted && setup.ready() {
            let id = chat.ok_or(SIGNAL)?;
            let info = setup.relay.take().ok_or(SIGNAL)?;
            timeout(Duration::from_secs(10), link.bind(id, info))
                .await
                .map_err(|_| TIMEOUT)??;
            if tx.is_closed() {
                return Err(SESSION);
            }
            bound = true;
            let controls = Controls::default();
            send(&engine, controls.message())?;
            pending_audio = Some(controls.effective());
            deadline = Some(Tick::now() + Duration::from_secs(4));
        } else if incoming.is_none() && chat.is_none() && setup.ready() {
            if tx.is_closed() {
                return Err(SESSION);
            }
            *chat = Some(
                timeout(Duration::from_secs(10), link.request())
                    .await
                    .map_err(|_| TIMEOUT)??,
            );
            tx.send(Status::new(State::Calling)).map_err(|_| SESSION)?;
            deadline = Some(Tick::now() + Duration::from_secs(45));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speech_is_local_to_a_live_listening_call_and_only_notifies_on_edges() {
        let mut status = Status::new(State::Calling);
        assert!(!status.set_speaking(true));
        status.state = State::Live {
            since: Instant::now(),
            muted: true,
        };
        assert!(status.set_speaking(true));
        assert!(!status.set_speaking(true));
        assert!(status.speaking);
        status.deafened = true;
        assert!(status.set_speaking(true));
        assert!(!status.speaking);
        assert!(!status.set_speaking(true));
        assert!(!Status::new(State::Ended).set_speaking(true));
        assert!(matches!(
            parse(r#"{"type":"speaking","active":true}"#),
            Ok(Media::Speaking { active: true })
        ));
    }

    #[test]
    fn deafen_preserves_the_local_microphone_choice() {
        for mic_muted in [false, true] {
            let mut controls = Controls::default();
            assert_eq!(controls.mute(mic_muted), mic_muted);
            assert_eq!(controls.effective(), (mic_muted, false));
            assert!(controls.deafen(true));
            assert!(!controls.deafen(true));
            assert!(!controls.mute(!mic_muted));
            assert_eq!(controls.effective(), (true, true));
            assert_eq!(
                controls.message(),
                json!({"type":"live","muted":true,"deafened":true})
            );
            assert!(controls.deafen(false));
            assert!(!controls.deafen(false));
            assert_eq!(controls.effective(), (mic_muted, false));
            assert_eq!(
                controls.message(),
                json!({"type":"live","muted":mic_muted,"deafened":false})
            );
        }
    }

    #[test]
    fn microphone_failures_give_specific_guidance_without_device_details() {
        for (code, message) in [
            ("mic_denied", "Проверьте доступ к микрофону в Windows"),
            ("mic_missing", "Подключите микрофон и повторите звонок"),
            ("mic_busy", "Микрофон занят или недоступен"),
            ("mic", "Микрофон недоступен. Проверьте устройство"),
        ] {
            let raw = json!({"type":"error","reason":code,"detail":"private device"}).to_string();
            assert_eq!(parse(&raw).err(), Some(message));
        }
    }

    #[test]
    fn media_messages_cannot_grant_remote_calls_or_echo_secrets() {
        for raw in [
            r#"{"type":"accepted"}"#,
            r#"{"type":"live"}"#,
            r#"{"type":"live","muted":true}"#,
            r#"{"type":"live","muted":1,"deafened":false}"#,
            r#"{"type":"live","muted":true,"deafened":"yes"}"#,
            r#"{"type":"deafen","deafened":false}"#,
            r#"{"type":"error","reason":"private message"}"#,
        ] {
            assert!(!parse(raw).err().unwrap().contains("private"));
        }
        assert!(parse(&"x".repeat(160 * 1024 + 1)).is_err());
    }
    #[test]
    fn mute_preempts_remote_receipts_without_losing_them() {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (one, first) = tokio::sync::oneshot::channel();
                let (two, second) = tokio::sync::oneshot::channel();
                let mut queue = Receipts::default();
                let (toggle, mut mute) = watch::channel(Controls::default());
                queue.push(first).unwrap();
                queue.push(second).unwrap();
                two.send(Err("late")).unwrap();
                toggle.send_if_modified(|c| c.deafen(true));
                tokio::select! {
                    biased;
                    _=queue.next()=>panic!("out-of-order response"),
                    action=mute.changed()=>action.unwrap(),
                }
                assert_eq!(mute.borrow_and_update().effective(), (true, true));
                one.send(Ok(())).unwrap();
                assert_eq!(queue.next().await, Ok(()));
                assert_eq!(queue.next().await, Err("late"));
                let (closed, rx) = tokio::sync::oneshot::channel();
                queue.push(rx).unwrap();
                drop(closed);
                assert_eq!(queue.next().await, Err(SESSION));
            });
    }
    #[test]
    fn remote_offers_wait_for_their_exact_ack_without_rounding_versions() {
        let mut q = Updates::default();
        for v in [u64::MAX - 1, u64::MAX - 1, 12, u64::MAX] {
            q.push(v, "sdp".into(), vec![99]).unwrap();
        }
        let first = q.next().unwrap();
        assert_eq!(first["version"], 1);
        assert!(q.next().is_none());
        assert!(q.applied(2).is_err());
        assert_eq!(q.applied(1), Ok(u64::MAX - 1));
        assert_eq!(q.next().unwrap()["version"], 2);
        assert!(q.applied(1).is_err());
        assert_eq!(q.applied(2), Ok(u64::MAX));
        assert!(q.next().is_none());
    }
}
