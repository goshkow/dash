use super::*;

// Keep the public name and Steam ID together. Editing never mutates the shared
// contact, and a reorder of the roster cannot retarget an outstanding write.
pub(super) struct Edit {
    profile: u64,
    generation: u64,
    owner: u64,
    peer: u64,
    name: String,
    before: String,
    api: Option<dash_cm::Social>,
}

#[cfg(any(test, feature = "previews"))]
const SAMPLE: u64 = 0x0110_0001_ffff_ffdf;

impl Launcher {
    pub(crate) fn steam_alias(&self, id: u64) -> Option<String> {
        let account = &self.rt.steam;
        #[cfg(any(test, feature = "previews"))]
        if self.demo && id == SAMPLE && account.id == Some(SAMPLE - 1) {
            return Some("Саша".to_string());
        }
        if !account.connected() || self.rt.profile_key != self.rt.selected_profile_key() {
            return None;
        }
        account.social.as_ref()?.nickname(account.id?, id)
    }

    pub(crate) fn is_steam_alias(&self) -> bool {
        self.social.steam_alias.is_some()
    }

    fn alias_contact(&self, e: &Edit) -> Option<usize> {
        let steam = &self.rt.steam;
        if self.rt.profile_key != e.profile
            || steam.generation != e.generation
            || steam.id != Some(e.owner)
        {
            return None;
        }
        match (&e.api, &steam.social) {
            (Some(a), Some(b)) if a.same_session(b) => {}
            #[cfg(any(test, feature = "previews"))]
            (None, None) if self.demo && e.peer == SAMPLE => {}
            _ => return None,
        }
        self.steam_alias(e.peer)?;
        self.rt
            .contacts
            .iter()
            .position(|f| f.id == e.peer && f.store == Store::Steam)
    }

    pub(super) fn editing_steam_alias(&self, serial: u64) -> Option<(&str, &str)> {
        let edit = self.social.steam_alias.as_ref()?;
        if self.social.serial != serial || self.popup != D::Social(View::Alias(serial)) {
            return None;
        }
        let index = self.alias_contact(edit)?;
        if self.rt.contacts[index].name != edit.name
            || (!self.social.busy && self.steam_alias(edit.peer)? != edit.before)
        {
            return None;
        }
        Some((&edit.name, &edit.before))
    }

    pub(super) fn open_steam_alias(&mut self, owner: u64, peer: u64, generation: u64) {
        if self.rt.steam.generation != generation
            || self.rt.steam.id != Some(owner)
            || self.social.submitting.is_some()
            || !self.friend_window(Store::Steam, peer)
        {
            return;
        }
        let D::Friend(index) = self.popup else { return };
        let Some(before) = self.steam_alias(peer) else {
            return;
        };
        let name = self.rt.contacts[index].name.clone();
        self.social.reset();
        if !self.social.query.replace(&before, 32) && !before.is_empty() {
            self.notice("Не удалось открыть текущий псевдоним в DASH.");
            return;
        }
        self.social.steam_alias = Some(Edit {
            profile: self.rt.profile_key,
            generation,
            owner,
            peer,
            name,
            before,
            api: self.rt.steam.social.clone(),
        });
        self.popup = D::Social(View::Alias(self.social.serial));
    }

    pub(super) fn back_steam_alias(&mut self) {
        self.popup = self
            .social
            .steam_alias
            .as_ref()
            .and_then(|e| self.alias_contact(e))
            .map_or(D::None, D::Friend);
        self.social.reset();
    }

    pub(super) fn save_steam_alias(&mut self, serial: u64, remove: bool, cx: &mut Cx) {
        if self.demo
            || cfg!(any(test, feature = "previews"))
            || self.social.busy
            || self.social.submitting.is_some()
            || self.editing_steam_alias(serial).is_none()
        {
            return;
        }
        let Some(edit) = self.social.steam_alias.as_ref() else {
            return;
        };
        let after = self.social.query.text.trim();
        if remove {
            if !self.social.query.text.is_empty() || edit.before.is_empty() {
                return;
            }
        } else if after.is_empty() || after.chars().count() > 32 || after.chars().any(unsafe_char) {
            self.social.error = Some("Введите от 1 до 32 видимых символов.");
            return;
        }
        if after == edit.before {
            return;
        }
        let Some(reply) = edit
            .api
            .as_ref()
            .and_then(|s| s.submit_nickname(edit.owner, edit.peer, &edit.before, after))
        else {
            self.social.error = Some(NOT_QUEUED);
            return;
        };
        self.social.busy = true;
        self.social.submitting = Some(serial);
        self.social.error = None;
        cx.spawn(async move |weak, cx| {
            let outcome = reply.await.unwrap_or(Err(SocialError::Unconfirmed));
            let _ = weak.update(cx, |app, cx| {
                if app.social.submitting == Some(serial) {
                    app.social.submitting = None;
                }
                if app.social.serial != serial || app.popup != D::Social(View::Alias(serial)) {
                    return;
                }
                app.social.busy = false;
                match outcome {
                    Ok(()) => app.back_steam_alias(),
                    Err(SocialError::Changed) => app.social.error = Some(CHANGED),
                    Err(SocialError::Rejected(84)) => {
                        app.social.error = Some("Слишком много запросов. Повторите позже.")
                    }
                    Err(SocialError::Rejected(_)) => {
                        app.social.error = Some("Steam отклонил изменение псевдонима.")
                    }
                    Err(SocialError::Unconfirmed) => {
                        app.social.error =
                            Some("Steam не подтвердил изменение. Проверьте список друзей.")
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_steam_alias(&mut self, editor: bool, cx: &mut Cx) {
        if !self.demo {
            return;
        }
        if self.rt.contacts.is_empty() {
            self.rt.contacts = crate::runtime::Runtime::preview().contacts;
        }
        let Some(i) = self
            .rt
            .contacts
            .iter()
            .position(|f| f.store == Store::Steam)
        else {
            return;
        };
        self.rt.contacts[i].id = SAMPLE;
        self.rt.contacts[i].name = "Atlas".to_owned();
        self.rt.steam.id = Some(SAMPLE - 1);
        self.goto(crate::P::Friends);
        self.friends_filter = Some(Store::Steam);
        self.popup = D::Friend(i);
        if editor {
            self.open_steam_alias(SAMPLE - 1, SAMPLE, self.rt.steam.generation);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn steam_nickname_is_private_searchable_and_bound_to_the_same_friend(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_steam_alias(false, cx);
            let D::Friend(i) = a.popup else {
                panic!("missing Steam friend")
            };
            assert!(a.contact_matches(i, "steam саша atlas"));
            assert_eq!(a.rt.contacts[i].name, "Atlas");
            let _ = a.popup_view(860., 530., cx);
            a.open_steam_alias(SAMPLE - 1, SAMPLE, a.rt.steam.generation + 1);
            assert!(a.popup == D::Friend(i));
            a.preview_steam_alias(true, cx);
            let D::Social(View::Alias(serial)) = a.popup else {
                panic!("missing editor")
            };
            assert_eq!(a.editing_alias(serial), Some(("Atlas", "Саша")));
            let _ = a.popup_view(860., 530., cx);
            let other = (i + 1) % a.rt.contacts.len();
            a.rt.contacts.swap(i, other);
            assert!(a.editing_alias(serial).is_some());
            a.back_steam_alias();
            assert!(a.popup == D::Friend(other));
            a.open_steam_alias(SAMPLE - 1, SAMPLE, a.rt.steam.generation);
            let serial = a.social.serial;
            a.rt.steam.id = Some(SAMPLE - 2);
            assert!(a.editing_alias(serial).is_none());
            assert!(!a.contact_matches(other, "саша"));
            a.back_steam_alias();
            assert!(a.popup == D::None && a.social.query.text.is_empty());
        });
    }
}
