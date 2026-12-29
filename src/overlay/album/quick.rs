//! F12 and controller captures share the album's owner, encoder and WGC path.
//! They do not require a gallery window or change the current overlay section.
use super::*;
use std::sync::Weak;

#[derive(Default)]
pub(in crate::overlay) struct QuickShot(Option<Arc<()>>);

impl QuickShot {
    pub(super) fn busy(&self) -> bool {
        self.0.is_some()
    }

    fn begin(&mut self) -> Option<Weak<()>> {
        if self.busy() {
            return None;
        }
        Some(Arc::downgrade(self.0.insert(Arc::new(()))))
    }

    fn owns(&self, token: &Weak<()>) -> bool {
        self.0
            .as_ref()
            .is_some_and(|active| Weak::ptr_eq(&Arc::downgrade(active), token))
    }
}

struct Target {
    game: Surface,
    foreground: Surface,
    session: Session,
    initial: Option<Scope>,
}

impl Target {
    fn current(&self, app: &Launcher) -> bool {
        self.initial.is_some()
            && scope(app, &self.session) == self.initial
            && self
                .game
                .matches_game(&self.session, &app.rt.overlay.watch.games)
    }
}

impl Panel {
    fn frame_target(&self, w: &Window) -> Option<Target> {
        if !w.is_window_active()
            || !self.focus.is_focused(w)
            || self.workspace.closing_overlay.is_some()
            || self.album.shot == Shot::Capturing
        {
            return None;
        }
        Some(Target {
            foreground: Surface::of(w)?,
            game: self.game,
            session: self.session.clone(),
            initial: self.album.initial,
        })
    }

    pub(crate) fn capture_game_frame(&self, w: &Window, cx: &mut Context<Self>) -> bool {
        self.frame_target(w).is_some_and(|target| {
            self.owner
                .update(cx, |app, cx| app.start_game_frame(target, cx))
        })
    }
}

impl Launcher {
    /// Controller action. Only a verified foreground game or its own focused
    /// panel may supply the target. An arbitrary foreground HWND is never used.
    pub(crate) fn capture_game_frame(&mut self, cx: &mut Cx) -> bool {
        if let Some(active) = self
            .rt
            .overlay
            .bound
            .upgrade()
            .filter(|b| b.game.visible_foreground())
        {
            let target = Target {
                game: active.game,
                foreground: active.game,
                session: active.session.clone(),
                initial: scope(self, &active.session),
            };
            return self.start_game_frame(target, cx);
        }
        let target = overlay_window(cx).and_then(|window| {
            window
                .update(cx, |p, w, _| p.frame_target(w))
                .ok()
                .flatten()
        });
        target.is_some_and(|target| self.start_game_frame(target, cx))
    }

    pub(in crate::overlay) fn capture_bound_frame(
        &mut self,
        binding: &Weak<hotkey::Bound>,
        cx: &mut Cx,
    ) -> bool {
        hotkey::Bound::current(binding, &self.rt.overlay.bound)
            && self.foreground_dash_game()
            && self.capture_game_frame(cx)
    }

    fn start_game_frame(&mut self, target: Target, cx: &mut Cx) -> bool {
        if cfg!(any(test, feature = "previews"))
            || self.demo
            || !target.foreground.visible_foreground()
            || target.session.game(self).is_none()
        {
            return false;
        }
        let Some(owner) = target.initial.filter(|_| target.current(self)) else {
            layout::notify_capture(target.foreground, Err("Галерея игры недоступна."), cx);
            return false;
        };
        let Some(token) = self.rt.overlay.quick_shot.begin() else {
            return false;
        };
        let recv = match request_frame(
            target.game,
            target.session.clone(),
            self.rt.overlay.watch.games.clone(),
        ) {
            Ok(recv) => recv,
            Err(reason) => {
                self.rt.overlay.quick_shot = QuickShot::default();
                layout::notify_capture(target.foreground, Err(reason), cx);
                return false;
            }
        };
        cx.spawn(async move |launcher, cx| {
            let frame = recv
                .recv()
                .await
                .unwrap_or(Err("Не удалось получить снимок."));
            // Before writing, validate both the original account/store and the
            // game process again. The encoder also checks this permit at commit.
            let valid = launcher
                .update(cx, |app, _| {
                    app.rt.overlay.quick_shot.owns(&token)
                        && target.current(app)
                        && (target.foreground.visible_foreground()
                            || target.game.visible_foreground())
                })
                .unwrap_or(false);
            let result = match frame {
                Ok(image) if valid => {
                    let active = token.clone();
                    let dims = image.dimensions();
                    let store = target.session.store;
                    cx.background_spawn(async move {
                        captures::save_for(owner, store, image, active).map(|_| dims)
                    })
                    .await
                }
                Ok(_) => Err("Окно игры изменилось."),
                Err(reason) => Err(reason),
            };
            let panel = launcher
                .update(cx, |app, cx| {
                    if !app.rt.overlay.quick_shot.owns(&token) {
                        return None;
                    }
                    app.rt.overlay.quick_shot = QuickShot::default();
                    if target.foreground.visible_foreground() {
                        layout::notify_capture(target.foreground, result, cx);
                    } else if target.game.visible_foreground() {
                        layout::notify_capture(target.game, result, cx);
                    }
                    if result.is_err() || !target.current(app) {
                        return None;
                    }
                    refresh_gallery(app, &target.session, cx);
                    overlay_window(cx)
                })
                .ok()
                .flatten();
            if let Some(window) = panel {
                let _ = window.update(cx, |p, w, cx| {
                    if p.session == target.session
                        && p.game == target.game
                        && p.album.gallery.owner == Some(owner)
                        && p.album.gallery.page == 0
                        && p.album.gallery.selected.is_none()
                        && p.album.shot != Shot::Capturing
                        && p.can_view_album(w, p.owner.read(cx))
                    {
                        captures::clear(w, cx);
                        p.album.shot = Shot::Saved;
                        p.album_page(owner, 0, None, w, cx);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_stale_capture_cannot_commit_or_complete_a_new_users_request() {
        let mut shot = QuickShot::default();
        let old = shot.begin().unwrap();
        assert!(shot.owns(&old));
        assert!(shot.begin().is_none());
        shot = QuickShot::default();
        let new = shot.begin().unwrap();
        assert!(old.upgrade().is_none());
        assert!(!shot.owns(&old));
        assert!(shot.owns(&new));
    }
}
