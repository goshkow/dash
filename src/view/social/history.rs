use super::*;

impl FriendSearch {
    pub(super) fn current(&self, app: &Launcher) -> bool {
        self.profile == app.rt.profile_key
            && self.steam == (app.rt.steam.id, app.rt.steam.generation)
            && self.epic.0 == app.rt.egs.id
            && self.epic.1 == app.rt.egs.generation
    }
}

impl Launcher {
    // Keep only the direct return to Friends, including an Epic → Steam
    // linked profile visit. Selecting any other tab ends that return path.
    pub(crate) fn remember_friend_search(&mut self, next: P) {
        if !matches!(next, P::Showcase | P::EpicFriend(_)) {
            self.friend_return = None;
        } else if self.page == P::Friends {
            self.blur_friend_search();
            self.friend_return = self.friend_search.take();
        }
    }

    pub(super) fn reconcile_friend_return(&mut self) {
        if self
            .friend_return
            .as_ref()
            .is_some_and(|s| !s.current(self))
        {
            self.friend_return = None;
            if let Some((_, offset, _)) = self.history.iter_mut().rfind(|row| row.0 == P::Friends) {
                *offset = 0.;
            }
        }
    }

    pub(crate) fn restore_friend_search(&mut self, offset: f32) -> f32 {
        if self.page == P::Friends {
            self.editing = false;
            if let Some(search) = self.friend_return.take() {
                if !search.current(self) {
                    return 0.;
                }
                self.friend_search = Some(search);
            }
        }
        offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    use gpui::TestAppContext;

    #[gpui::test]
    fn profile_back_restores_presence_text_and_scroll_without_keyboard_focus(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.rt = runtime::Runtime::preview();
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("missing friend")
            };
            let steam = a.rt.contacts[i].linked_steam.unwrap();
            a.popup = D::None;
            for epic in [false, true] {
                a.preview_friends_playing();
                a.preview_friend_search("Лис");
                a.scroll = 72.;
                if epic {
                    assert!(a.open_friend_profile(i, cx));
                }
                a.show_steam_profile(steam);
                assert!(a.page == P::Showcase && a.friend_search.is_none() && !a.editing);
                a.go_back();
                if epic {
                    assert!(matches!(a.page, P::EpicFriend(_)));
                    a.go_back();
                }
                assert!(a.page == P::Friends && !a.editing);
                assert_eq!(a.friend_query(), "Лис");
                assert!(a.friend_presence() == Presence::Playing);
                assert_eq!((a.scroll, a.target), (72., 72.));
            }
        });
    }

    #[gpui::test]
    fn profile_back_never_restores_a_search_after_account_or_tab_changes(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, _| {
            a.rt = runtime::Runtime::preview();
            a.goto(P::Friends);
            for change in 0..4 {
                a.preview_friends_playing();
                a.preview_friend_search("локальный запрос");
                a.scroll = 33.;
                a.goto(P::Showcase);
                match change {
                    0 => a.rt.steam.generation += 1,
                    1 => a.rt.egs.generation += 1,
                    2 => a.rt.profile_key += 1,
                    _ => {
                        a.goto(P::Shop);
                        a.go_back();
                    }
                }
                if change == 1 {
                    a.reconcile_friend_search();
                }
                a.go_back();
                assert!(a.page == P::Friends && a.friend_search.is_none() && !a.editing);
                if change != 3 {
                    assert_eq!((a.scroll, a.target), (0., 0.));
                }
            }
        });
    }
}
