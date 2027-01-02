//! Display store agreements before dispatch. Decisions are local to a DASH
//! profile, Steam account, app and document revision. Never edit Steam's files.
mod data;
use crate::{article_data::Paragraph, model::Target, Cx, Launcher, Popup};
use data::Document;
use gpui::{point, px, ScrollHandle};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Toggle,
    Accept,
    Decline,
    Retry,
}
#[derive(Clone, Copy)]
pub(crate) enum Operation {
    // Keep repair tickets, verification and the selected destination intact
    // through asynchronous review. Revalidate the original request on resume.
    Install(crate::install::Request),
    Resume(u64),
    Play(Option<(u32, u64, Option<dash_cm::Lobby>)>),
}
#[derive(Clone, PartialEq, Eq, Hash)]
struct Scope {
    profile: u64,
    session: u64,
    user: u64,
    app: u32,
    region: String,
    build: Option<String>,
}
impl Scope {
    fn key(&self) -> String {
        format!("{}:{}", self.user, self.app)
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Gate {
    Ready,
    Review,
}

#[derive(Default)]
pub(crate) struct Checks {
    approved: HashMap<Scope, Instant>,
    loading: HashSet<Scope>,
    // Keep only a few unread documents. They are never persisted in the queue.
    review: HashMap<Scope, (Instant, Option<Vec<Document>>)>,
}

impl Checks {
    fn gate(&mut self, scope: &Scope) -> Option<Gate> {
        self.approved
            .retain(|_, at| at.elapsed() < Duration::from_secs(3600));
        self.review
            .retain(|_, (at, _)| at.elapsed() < Duration::from_secs(300));
        if self.approved.contains_key(scope) {
            Some(Gate::Ready)
        } else if self.review.contains_key(scope) {
            Some(Gate::Review)
        } else {
            None
        }
    }

    fn background_result(
        &mut self,
        scope: Scope,
        docs: Option<Vec<Document>>,
        accepted: &[String],
    ) {
        if docs
            .as_ref()
            .is_some_and(|v| v.iter().all(|d| accepted.contains(&digest(d))))
        {
            self.approved.insert(scope, Instant::now());
            return;
        }
        if self.review.len() >= 4 {
            if let Some(key) = self
                .review
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(key, _)| key.clone())
            {
                self.review.remove(&key);
            }
        }
        self.review.insert(scope, (Instant::now(), docs));
    }
}
struct Request {
    scope: Scope,
    uid: String,
    slot: usize,
    dir: PathBuf,
    op: Operation,
}
const CHECK_HINT: Duration = Duration::from_millis(950);

pub(crate) struct Dialog {
    pub ticket: u64,
    pub game: String,
    pub owner: String,
    pub body: Body,
    silent_until: Option<Instant>,
    pub scroll: ScrollHandle,
    pub checked: bool,
    request: Request,
    pending: VecDeque<Document>,
    digests: Vec<String>,
    total: usize,
}
pub(crate) enum Body {
    Loading,
    Error(&'static str),
    Reading {
        title: String,
        url: String,
        paragraphs: Vec<Paragraph>,
        number: usize,
        count: usize,
    },
}

fn digest(doc: &Document) -> String {
    let mut hash = Sha256::new();
    for (tag, text) in
        [(0u8, &doc.url), (1, &doc.title)]
            .into_iter()
            .chain(doc.paragraphs.iter().map(|p| match p {
                Paragraph::Text(t) => (2, t),
                Paragraph::Heading(t) => (3, t),
                Paragraph::Bullet(t) => (4, t),
                Paragraph::Illustration { url, thumb } => (if *thumb { 5 } else { 6 }, url),
            }))
    {
        hash.update([tag]);
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn ticket() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
impl Dialog {
    fn new(game: String, owner: String, request: Request) -> Self {
        Self {
            ticket: ticket(),
            game,
            owner,
            request,
            body: Body::Loading,
            silent_until: Some(Instant::now() + CHECK_HINT),
            scroll: Default::default(),
            checked: false,
            pending: Default::default(),
            digests: vec![],
            total: 0,
        }
    }
    // Give fast metadata checks time to finish without flashing a modal.
    // The guard remains active throughout and never accepts a document.
    pub(crate) fn silent_check(&self) -> bool {
        matches!(self.body, Body::Loading)
            && self.silent_until.is_some_and(|until| Instant::now() < until)
    }
    pub(crate) fn checking_game(&self, uid: &str) -> bool {
        self.request.uid == uid
            && self.silent_check()
            && matches!(self.request.op, Operation::Play(_))
    }
    fn show(&mut self, body: Body) {
        self.ticket = ticket();
        // Only the initial check has a delayed redraw. Keep explicit retries visible.
        self.silent_until = None;
        self.body = body;
        self.checked = false;
        self.scroll = Default::default();
    }
    fn next_document(&mut self) -> bool {
        let Some(doc) = self.pending.pop_front() else {
            return false;
        };
        self.show(Body::Reading {
            title: doc.title,
            url: doc.url,
            paragraphs: doc.paragraphs,
            number: self.total - self.pending.len(),
            count: self.total,
        });
        true
    }
    fn load(&mut self, docs: Vec<Document>, accepted: &[String]) -> bool {
        self.digests = docs.iter().map(digest).collect();
        self.pending = docs
            .into_iter()
            .zip(&self.digests)
            .filter_map(|(doc, id)| (!accepted.contains(id)).then_some(doc))
            .collect();
        self.total = self.pending.len();
        self.next_document()
    }
    fn current(&self, app: &Launcher) -> Option<usize> {
        let r = &self.request;
        let s = &r.scope;
        if app.rt.loading
            || app.rt.login.active()
            || app.rt.profile_key != s.profile
            || app.rt.selected_profile_key() != s.profile
            || app.region.steam() != s.region
            || !app.rt.all_steam().any(|a| {
                a.generation == s.session
                    && a.id == Some(s.user)
                    && a.connected()
                    && !a.licenses_changing
            })
        {
            return None;
        }
        let target = Target::Steam(s.app);
        if !app.rt.owners(&target).contains(&s.session)
            || app.requested_version(&target, &r.dir, s.session) != s.build
        {
            return None;
        }
        if !matches!(r.op, Operation::Play(Some(_)) | Operation::Resume(_))
            && app.rt.preferred_owner(&target) != Some(s.session)
        {
            return None;
        }
        app.games.iter().position(|g| {
            g.uid == r.uid
                && !app.hidden(g)
                && g.sources
                    .get(r.slot)
                    .is_some_and(|source| source.target == target && source.dir == r.dir)
        })
    }
}
impl Launcher {
    fn agreement_scope(&self, app: u32, dir: &Path, session: u64) -> Option<Scope> {
        let account = self
            .rt
            .all_steam()
            .find(|a| a.generation == session && a.connected() && !a.licenses_changing)?;
        Some(Scope {
            profile: self.rt.profile_key,
            session,
            user: account.id?,
            app,
            region: self.region.steam().to_owned(),
            build: self.requested_version(&Target::Steam(app), dir, session),
        })
    }

    // The desktop client may need time to sign in. Confirm the same approval
    // is still current for this build, region, account and session before launch.
    pub(crate) fn launch_approved(&mut self, app: u32, dir: &Path, session: u64) -> bool {
        self.agreement_scope(app, dir, session)
            .is_some_and(|scope| self.agreement_checks.gate(&scope) == Some(Gate::Ready))
    }

    // The scheduler revalidates the full offer on the next tick. A background
    // request never creates a dialog or authorizes a different build.
    pub(crate) fn update_agreements(
        &mut self,
        app: u32,
        dir: &Path,
        session: u64,
        cx: &mut Cx,
    ) -> Option<Gate> {
        // A hidden window cannot collect credentials or consent. Leave that
        // job for manual review instead of keeping the tray alive indefinitely.
        // In-flight background lookups still wait for their actual response.
        if self.rt.login.active() {
            return self.rt.background_games.draining().then_some(Gate::Review);
        }
        if self.rt.loading || self.rt.profile_key != self.rt.selected_profile_key() {
            return None;
        }
        let Some(scope) = self.agreement_scope(app, dir, session) else {
            // A disconnected owner cannot hold up the remaining queue.
            return Some(Gate::Review);
        };
        if self
            .agreement
            .as_ref()
            .is_some_and(|d| d.request.scope == scope)
        {
            return self.rt.background_games.draining().then_some(Gate::Review);
        }
        let gate = self.agreement_checks.gate(&scope);
        if gate.is_none() {
            self.fetch_agreements(scope, cx);
        }
        gate
    }

    pub(crate) fn check_agreements(
        &mut self,
        i: usize,
        slot: usize,
        session: u64,
        op: Operation,
        cx: &mut Cx,
    ) -> bool {
        if self.demo || cfg!(any(test, feature = "previews")) {
            return false;
        }
        self.request_agreement(i, slot, session, op, cx)
    }
    fn request_agreement(
        &mut self,
        i: usize,
        slot: usize,
        session: u64,
        op: Operation,
        cx: &mut Cx,
    ) -> bool {
        if self.agreement.is_some() {
            return true;
        }
        let Some(g) = self.games.get(i) else {
            return true;
        };
        let Some(source) = g.sources.get(slot) else {
            return true;
        };
        let Target::Steam(app) = source.target else {
            return false;
        };
        let Some(scope) = self.agreement_scope(app, &source.dir, session) else {
            self.notice("Не удалось проверить владельца игры. Проверьте подключение к Steam.");
            return true;
        };
        if self.agreement_checks.gate(&scope) == Some(Gate::Ready) {
            return false;
        }
        let owner = self
            .rt
            .all_steam()
            .find(|a| a.generation == session)
            .map(|a| a.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| scope.user.to_string());
        let request = Request {
            scope: scope.clone(),
            uid: g.uid.clone(),
            slot,
            dir: source.dir.clone(),
            op,
        };
        let mut dialog = Dialog::new(g.title.clone(), owner, request);
        if let Some((_, Some(docs))) = self.agreement_checks.review.remove(&scope) {
            let accepted = self
                .rt
                .prefs
                .game_agreements
                .get(&scope.key())
                .map(Vec::as_slice)
                .unwrap_or_default();
            if !dialog.load(docs, accepted) {
                self.agreement_checks.approved.insert(scope, Instant::now());
                return false;
            }
        }
        self.popup = Popup::None;
        let loading = matches!(dialog.body, Body::Loading);
        let token = dialog.ticket;
        self.agreement = Some(dialog);
        if loading {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(CHECK_HINT).await;
                let _ = weak.update(cx, |app, cx| {
                    if app
                        .agreement
                        .as_ref()
                        .is_some_and(|d| d.ticket == token && matches!(d.body, Body::Loading))
                    {
                        cx.notify();
                    }
                });
            })
            .detach();
            self.fetch_agreements(scope, cx);
        }
        cx.notify();
        true
    }
    fn fetch_agreements(&mut self, scope: Scope, cx: &mut Cx) {
        if !self.agreement_checks.loading.insert(scope.clone()) {
            return;
        }
        let s = scope.clone();
        let task = cx
            .background_executor()
            .spawn(async move { data::load(s.app, &s.region) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |app, cx| {
                app.agreement_checks.loading.remove(&scope);
                app.reconcile_agreement();
                if app.rt.profile_key != scope.profile
                    || app.rt.selected_profile_key() != scope.profile
                    || !app
                        .rt
                        .all_steam()
                        .any(|a| a.generation == scope.session && a.id == Some(scope.user))
                {
                    return;
                }
                let accepted = app
                    .rt
                    .prefs
                    .game_agreements
                    .get(&scope.key())
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let Some(d) = app
                    .agreement
                    .as_mut()
                    .filter(|d| d.request.scope == scope && matches!(d.body, Body::Loading))
                else {
                    app.agreement_checks
                        .background_result(scope, result.ok(), accepted);
                    return;
                };
                match result {
                    Ok(docs) => {
                        if !d.load(docs, accepted) {
                            app.resume_agreement(cx);
                        }
                    }
                    Err(reason) => d.show(Body::Error(reason)),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn reconcile_agreement(&mut self) {
        if !self.demo
            && self
                .agreement
                .as_ref()
                .is_some_and(|d| d.current(self).is_none())
        {
            self.agreement = None;
            self.rt.accounts.chosen = None;
        }
    }
    fn resume_agreement(&mut self, cx: &mut Cx) {
        let Some(d) = self.agreement.take() else {
            return;
        };
        if self.demo || cfg!(any(test, feature = "previews")) {
            return;
        }
        let Some(i) = d.current(self) else {
            self.rt.accounts.chosen = None;
            return;
        };
        let r = d.request;
        if d.total > 0 {
            self.rt
                .prefs
                .game_agreements
                .insert(r.scope.key(), d.digests);
            self.save();
        }
        let (app, owner) = (r.scope.app, r.scope.session);
        self.agreement_checks
            .approved
            .insert(r.scope, Instant::now());
        match r.op {
            Operation::Resume(revision) => self.resume_reviewed_install(app, owner, revision, cx),
            Operation::Install(request) => self.queue_selection(i, r.slot, request, None, cx),
            Operation::Play(None)
                if self.games[i].installed() && self.transfer_for(&self.games[i]).is_none() =>
            {
                self.execute_selected(i, cx)
            }
            Operation::Play(None) => {
                self.rt.accounts.chosen = None;
                self.notice("Статус установки изменился. Проверьте загрузки перед запуском.");
            }
            Operation::Play(Some((app, owner, lobby))) => {
                self.execute_invitation(i, app, owner, lobby, cx)
            }
        }
    }
    pub(crate) fn agreement_action(&mut self, ticket: u64, action: Action, cx: &mut Cx) {
        self.reconcile_agreement();
        let Some(d) = self.agreement.as_mut().filter(|d| d.ticket == ticket) else {
            return;
        };
        match action {
            Action::Decline => {
                self.agreement = None;
                self.rt.accounts.chosen = None;
            }
            Action::Toggle if matches!(d.body, Body::Reading { .. }) => d.checked = !d.checked,
            Action::Accept if d.checked && matches!(d.body, Body::Reading { .. }) => {
                if !d.next_document() {
                    self.resume_agreement(cx);
                }
            }
            Action::Retry if matches!(d.body, Body::Error(_)) => {
                d.show(Body::Loading);
                let scope = d.request.scope.clone();
                self.fetch_agreements(scope, cx);
            }
            _ => return,
        }
        cx.notify();
    }
    pub(crate) fn agreement_key(&mut self, key: &str, cx: &mut Cx) {
        let Some(d) = self.agreement.as_ref() else {
            return;
        };
        let action = match key {
            "escape" => Action::Decline,
            "space" => Action::Toggle,
            "enter" if matches!(d.body, Body::Error(_)) => Action::Retry,
            "enter" => Action::Accept,
            _ => {
                let max = f32::from(d.scroll.max_offset().y);
                let current = f32::from(d.scroll.offset().y);
                let y = match key {
                    "up" => current + 46.,
                    "down" => current - 46.,
                    "pageup" => current + 280.,
                    "pagedown" => current - 280.,
                    "home" => 0.,
                    "end" => -max,
                    _ => return,
                }
                .clamp(-max, 0.);
                d.scroll.set_offset(point(px(0.), px(y)));
                cx.notify();
                return;
            }
        };
        self.agreement_action(d.ticket, action, cx)
    }
}
#[cfg(any(test, feature = "previews"))]
pub(crate) fn example_dialog() -> Dialog {
    let scope = Scope {
        profile: 1,
        session: 1,
        user: 1,
        app: 252490,
        region: "US".into(),
        build: None,
    };
    Dialog::new(
        "Rust".into(),
        "Игрок".into(),
        Request {
            scope,
            uid: "rust".into(),
            slot: 0,
            dir: Default::default(),
            op: Operation::Install(crate::install::Request::Install(None)),
        },
    )
}
#[cfg(any(test, feature = "previews"))]
fn example_document(n: usize) -> Document {
    Document{title:format!("Тестовый документ №{n}"),url:format!("https://store.steampowered.com/eula/252490_eula_{n}"),
        paragraphs:vec![Paragraph::Heading("Демонстрация интерфейса".into()),Paragraph::Text("Здесь отображается текст соглашения, которое опубликовал разработчик. В этом примере решение не сохраняется.".into())]}
}
#[cfg(feature = "previews")]
impl Launcher {
    pub(crate) fn preview_agreement(&mut self, scene: &str) {
        let mut d = example_dialog();
        match scene {
            "agreement-error" => d.show(Body::Error(
                "Не удалось получить полный текст соглашения из Steam.",
            )),
            "agreement-loading" => {}
            "agreement-next" => {
                d.load(vec![example_document(0), example_document(1)], &[]);
                d.next_document();
                d.checked = true;
            }
            _ => {
                let docs = data::load(252490, "US")
                    .ok()
                    .filter(|docs| !docs.is_empty())
                    .unwrap_or_else(|| vec![example_document(0)]);
                d.load(docs, &[]);
            }
        }
        self.agreement = Some(d);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repair_keeps_its_original_ticket_across_document_changes() {
        let mut d = example_dialog();
        d.request.op = Operation::Install(crate::install::Request::Repair(931));
        d.show(Body::Error("offline"));
        d.show(Body::Loading);
        assert!(d.load(vec![example_document(0), example_document(1)], &[]));
        assert!(d.next_document());
        assert!(!d.next_document());
        assert!(matches!(
            d.request.op,
            Operation::Install(crate::install::Request::Repair(931))
        ));
    }

    #[test]
    fn short_checks_do_not_flash_a_modal_or_hide_decisions() {
        let mut d = example_dialog();
        d.request.op = Operation::Play(None);
        assert!(d.checking_game("rust"));
        assert!(!d.checking_game("another"));
        d.silent_until = Some(Instant::now());
        assert!(!d.silent_check());
        d.silent_until = Some(Instant::now() + CHECK_HINT);
        d.show(Body::Error("offline"));
        assert!(!d.silent_check());
        assert!(d.load(vec![example_document(1)], &[]));
        assert!(!d.silent_check());
        assert!(!d.checked);
    }

    #[gpui::test]
    fn quick_retry_stays_visible_and_rejects_stale_actions(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            a.demo = true;
            let mut d = example_dialog();
            let scope = d.request.scope.clone();
            // Simulate an in-flight lookup so Retry never contacts Steam.
            a.agreement_checks.loading.insert(scope.clone());
            assert!(d.silent_check());
            d.show(Body::Error("offline"));
            let error = d.ticket;
            a.agreement = Some(d);
            a.agreement_action(error, Action::Retry, cx);
            let retry = a.agreement.as_ref().unwrap().ticket;
            assert_ne!(retry, error);
            a.agreement_action(error, Action::Decline, cx);
            a.agreement_action(retry, Action::Toggle, cx);
            a.agreement_action(retry, Action::Accept, cx);
            let d = a.agreement.as_ref().unwrap();
            assert!(matches!(d.body, Body::Loading));
            assert!(!d.silent_check() && !d.checked);
            assert!(!a.agreement_checks.approved.contains_key(&scope));
            assert!(!a.rt.prefs.game_agreements.contains_key(&scope.key()));
        });
    }

    #[test]
    fn acceptances_are_per_account_title_and_revision() {
        let mut d = example_dialog();
        let k = d.request.scope.key();
        d.request.scope.user += 1;
        assert_ne!(d.request.scope.key(), k);
        d.request.scope.user -= 1;
        d.request.scope.app += 1;
        assert_ne!(d.request.scope.key(), k);
        let mut doc = example_document(0);
        let old = digest(&doc);
        assert!(!d.load(vec![doc.clone()], std::slice::from_ref(&old)));
        doc.paragraphs
            .push(Paragraph::Text("Новая редакция".into()));
        assert!(d.load(vec![doc], &[old]));
    }
    #[test]
    fn automatic_lookup_requires_all_current_documents_for_this_revision() {
        let scope = example_dialog().request.scope;
        let doc = example_document(0);
        let accepted = [digest(&doc)];
        for (result, expected) in [
            (None, Gate::Review),
            (Some(vec![]), Gate::Ready),
            (Some(vec![doc.clone()]), Gate::Ready),
            (Some(vec![doc.clone(), example_document(1)]), Gate::Review),
        ] {
            let mut checks = Checks::default();
            checks.background_result(scope.clone(), result, &accepted);
            assert_eq!(checks.gate(&scope), Some(expected));
            let mut different = scope.clone();
            different.build = Some("101".into());
            assert_eq!(checks.gate(&different), None);
            different = scope.clone();
            different.session += 1;
            assert_eq!(checks.gate(&different), None);
        }
    }
    #[gpui::test]
    fn background_review_only_opens_on_resume_and_reuses_the_downloaded_document(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, cx| {
            let i = a.index("cs2");
            let _rx = a.rt.steam.test_update_catalog(730, 123);
            a.rt.profile_key = a.rt.selected_profile_key();
            let dir = PathBuf::from(r"D:\DASH Games\steam-730");
            a.games[i].sources = vec![crate::model::Launch {
                target: Target::Steam(730),
                dir: dir.clone(),
                bytes: 42,
            }];
            let owner = a.rt.steam.generation;
            let scope = a.agreement_scope(730, &dir, owner).unwrap();
            a.agreement_checks.loading.insert(scope.clone());
            assert_eq!(a.update_agreements(730, &dir, owner, cx), None);
            assert_eq!(a.agreement_checks.loading.len(), 1);
            a.agreement_checks.loading.remove(&scope);
            a.agreement_checks.background_result(
                scope.clone(),
                Some(vec![example_document(0)]),
                &[],
            );
            assert_eq!(
                a.update_agreements(730, &dir, owner, cx),
                Some(Gate::Review)
            );
            assert!(a.agreement.is_none());
            assert!(a.request_agreement(i, 0, owner, Operation::Resume(123), cx));
            let dialog = a.agreement.as_ref().unwrap();
            assert_eq!(dialog.current(a), Some(i));
            assert!(matches!(dialog.body, Body::Reading { .. }));
            assert!(!dialog.checked && a.agreement_checks.loading.is_empty());
            a.agreement_action(dialog.ticket, Action::Decline, cx);
            assert!(
                a.agreement.is_none() && !a.rt.prefs.game_agreements.contains_key(&scope.key())
            );
            assert_ne!(a.agreement_checks.gate(&scope), Some(Gate::Ready));
        });
    }
    #[gpui::test]
    fn review_is_bound_to_login_library_item_and_installation_path(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        let entity = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        entity.update(cx, |a, _| {
            let i = a.index("cs2");
            let _rx = a.rt.steam.test_update_catalog(730, 123);
            a.rt.profile_key = a.rt.selected_profile_key();
            a.games[i].sources = vec![crate::model::Launch {
                target: Target::Steam(730),
                dir: PathBuf::new(),
                bytes: 0,
            }];
            let mut d = example_dialog();
            d.request.uid = a.games[i].uid.clone();
            d.request.scope = Scope {
                profile: a.rt.profile_key,
                user: a.rt.steam.id.unwrap(),
                session: a.rt.steam.generation,
                app: 730,
                region: a.region.steam().into(),
                build: Some("123".into()),
            };
            assert_eq!(d.current(a), Some(i));
            a.games[i].sources[0].dir = PathBuf::from("new");
            assert!(d.current(a).is_none());
            a.games[i].sources[0].dir.clear();
            a.rt.steam.licenses_changing = true;
            assert!(d.current(a).is_none());
            a.rt.steam.licenses_changing = false;
            a.rt.profile_key += 1;
            assert!(d.current(a).is_none());
            a.rt.profile_key -= 1;
            assert_eq!(d.current(a), Some(i));
            a.agreement = Some(d);
            assert!(a.refresh_ticket().is_none());
            a.rt.steam.generation += 1;
            assert!(a.agreement.as_ref().unwrap().current(a).is_none());
        });
    }
    #[gpui::test]
    fn reader_requires_fresh_explicit_consent_for_every_document(cx: &mut gpui::TestAppContext) {
        let (app, ui) = cx.add_window_view(|w, cx| {
            let mut a = Launcher::new(cx.focus_handle(), Instant::now());
            a.demo = true;
            w.focus(&a.focus, cx);
            let mut d = example_dialog();
            assert!(d.load(vec![example_document(0), example_document(1)], &[]));
            a.agreement = Some(d);
            a
        });
        ui.simulate_resize(gpui::size(px(920.), px(600.)));
        ui.run_until_parked();
        let id = app.read_with(ui, |a, _| a.agreement.as_ref().unwrap().ticket);
        ui.simulate_keystrokes("enter");
        assert_eq!(
            id,
            app.read_with(ui, |a, _| a.agreement.as_ref().unwrap().ticket)
        );
        ui.simulate_click(point(px(70.), px(503.)), Default::default());
        ui.run_until_parked();
        assert!(app.read_with(ui, |a, _| a.agreement.as_ref().unwrap().checked));
        ui.simulate_click(point(px(790.), px(503.)), Default::default());
        ui.run_until_parked();
        app.update(ui, |a, cx| {
            a.agreement_action(id, Action::Toggle, cx);
            let second = a.agreement.as_ref().unwrap();
            assert_ne!(second.ticket, id);
            assert!(!second.checked);
            assert!(matches!(
                second.body,
                Body::Reading {
                    number: 2,
                    count: 2,
                    ..
                }
            ));
        });
        ui.simulate_keystrokes("escape");
        assert!(app.read_with(ui, |a, _| a.agreement.is_none()
            && a.rt.prefs.game_agreements.is_empty()
            && a.rt.starting.is_empty()));
    }
}
