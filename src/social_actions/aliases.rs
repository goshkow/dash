use super::*;

// Keep the opaque API address and the nickname that was displayed at edit
// time. A roster refresh may reorder friends without changing the generation.
#[derive(Clone)]
pub(super) struct Edit {
    profile: u64,
    generation: u64,
    peer: epic::Peer,
    before: String,
}

impl Launcher {
    pub(crate) fn epic_alias(&self, id: u64) -> Option<&str> {
        let account = &self.rt.egs;
        if self.rt.epic_live || (account.session.is_none() && !self.demo) {
            return None;
        }
        account.social.alias(&account.id, id)
    }

    fn same_peer(&self, edit: &Edit) -> bool {
        self.rt.profile_key == edit.profile
            && self.rt.egs.generation == edit.generation
            && self.epic_alias(edit.peer.id).is_some()
            && self.rt.egs.social.friend(edit.peer.id) == Some(&edit.peer)
    }

    pub(crate) fn editing_alias(&self, serial: u64) -> Option<(&str, &str)> {
        if self.is_steam_alias() {
            return self.editing_steam_alias(serial);
        }
        let edit = self.social.alias.as_ref()?;
        (self.social.serial == serial
            && self.same_peer(edit)
            && self.epic_alias(edit.peer.id) == Some(&edit.before))
        .then_some((&edit.peer.name, &edit.before))
    }

    pub(super) fn open_alias(&mut self, id: u64, generation: u64) {
        if self.rt.egs.generation != generation || self.social.submitting.is_some() {
            return;
        }
        let Some(profile) = self.epic_friend_profile(id) else {
            return;
        };
        let Some(before) = self.epic_alias(id) else {
            return;
        };
        let edit = Edit {
            profile: self.rt.profile_key,
            generation,
            peer: profile.peer.clone(),
            before: before.to_owned(),
        };
        self.social.reset();
        self.social.query.replace(&edit.before, epic::ALIAS_MAX);
        self.social.alias = Some(edit);
        self.popup = D::Social(View::Alias(self.social.serial));
    }

    pub(super) fn back_alias(&mut self, serial: u64) {
        if self.popup != D::Social(View::Alias(serial)) || self.social.serial != serial {
            return;
        }
        if self.is_steam_alias() {
            self.back_steam_alias();
            return;
        }
        self.popup = self
            .social
            .alias
            .as_ref()
            .filter(|edit| self.same_peer(edit))
            .and_then(|edit| {
                self.rt
                    .contacts
                    .iter()
                    .position(|f| f.id == edit.peer.id && f.store == Store::Epic)
            })
            .map_or(D::None, D::Friend);
        self.social.reset();
    }

    pub(super) fn alias_key(&mut self, serial: u64, event: &KeyDownEvent, cx: &mut Cx) {
        let key = &event.keystroke;
        if key.key == "escape" {
            self.back_alias(serial);
        } else if self.social.busy || self.editing_alias(serial).is_none() {
            return;
        } else if key.key == "enter" {
            // Removing a nickname always requires a click on the visible button.
            if !self.is_steam_alias() && !event.is_held && !self.social.query.text.trim().is_empty()
            {
                self.save_alias(serial, false, cx);
            }
        } else if self.is_steam_alias() {
            self.social.error = (!self.social.query.edit(key, 32, cx))
                .then_some("Псевдоним может содержать до 32 символов.");
        } else {
            self.social.error = (!self.social.query.edit(key, epic::ALIAS_MAX, cx))
                .then_some("Псевдоним может содержать до 16 символов.");
        }
        cx.notify();
    }

    pub(super) fn save_alias(&mut self, serial: u64, remove: bool, cx: &mut Cx) {
        if self.demo
            || self.popup != D::Social(View::Alias(serial))
            || self.social.submitting.is_some()
            || self.editing_alias(serial).is_none()
        {
            return;
        }
        if self.is_steam_alias() {
            self.save_steam_alias(serial, remove, cx);
            return;
        }
        let Some(edit) = self.social.alias.clone() else {
            return;
        };
        let after = self.social.query.text.trim().to_owned();
        if remove {
            if !self.social.query.text.is_empty() || edit.before.is_empty() {
                return;
            }
        } else if !epic::valid_alias(&after) {
            self.social.error = Some("Введите от 3 до 16 символов без спецзнаков.");
            return;
        }
        if edit.before == after {
            self.back_alias(serial);
            return;
        }
        let Some((api, change)) = self.rt.egs.begin_alias_change() else {
            self.social.error = Some("Обновление друзей занято. Повторите позже.");
            return;
        };
        self.social.busy = true;
        self.social.submitting = Some(serial);
        self.social.error = None;
        let job = cx.background_executor().spawn(epic_task(async move {
            epic::save_alias(&api, &edit.peer, &edit.before, &after, change).await?;
            Ok((edit, after))
        }));
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |app, cx| {
                if app.social.submitting == Some(serial) {
                    app.social.submitting = None;
                }
                let open =
                    app.social.serial == serial && app.popup == D::Social(View::Alias(serial));
                if open {
                    app.social.busy = false;
                }
                match result {
                    Ok((edit, after)) if app.same_peer(&edit) => {
                        app.rt
                            .egs
                            .social
                            .confirm_alias(&edit.peer, &edit.before, after);
                        if open {
                            app.back_alias(serial);
                        }
                    }
                    Err(reason) if open => app.social.error = Some(reason),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(any(test, feature = "previews"))]
    pub(crate) fn preview_epic_alias(&mut self, cx: &mut Cx) {
        if let D::Friend(i) = self.popup {
            if self.demo {
                self.open_alias(self.rt.contacts[i].id, self.rt.egs.generation);
                cx.notify();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn nickname_editor_never_follows_a_different_account_or_profile(cx: &mut TestAppContext) {
        let app = cx.new(|cx| Launcher::new(cx.focus_handle(), Instant::now()));
        app.update(cx, |a, cx| {
            a.preview_epic_friend(cx);
            let D::Friend(i) = a.popup else {
                panic!("missing friend")
            };
            let id = a.rt.contacts[i].id;
            let generation = a.rt.egs.generation;
            a.open_alias(id, generation + 1);
            assert!(a.popup == D::Friend(i));
            a.preview_epic_alias(cx);
            let D::Social(View::Alias(serial)) = a.popup else {
                panic!("missing nickname editor")
            };
            assert_eq!(a.editing_alias(serial), Some(("Mira", "Мира")));
            let _ = a.popup_view(860., 530., cx);
            a.rt.profile_key += 1;
            assert!(a.editing_alias(serial).is_none());
            a.rt.profile_key -= 1;
            a.back_alias(serial);
            assert!(a.popup == D::Friend(i));
            a.open_alias(id, generation);
            assert!(a.editing_alias(serial).is_none());
            let serial = a.social.serial;
            a.rt.egs.generation += 1;
            assert!(a.editing_alias(serial).is_none());
            a.back_alias(serial);
            assert!(a.popup == D::None && a.social.query.text.is_empty());
            assert!(a.rt.opened.is_empty());
        });
    }
}
